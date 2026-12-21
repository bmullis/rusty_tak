//! Opt-in read-only `.mbtiles` offline map tile archive reader.
//!
//! Serves raster (`png`, `jpg`, `webp`) and Mapbox Vector Tiles (`pbf`) directly
//! from a single SQLite `.mbtiles` file over the authenticated mTLS browser-map
//! listener. Opens strictly read-only (`SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only = ON`,
//! with automatic `immutable=1` URI fallback for read-only container volume mounts),
//! converts XYZ tile requests to MBTiles TMS rows, enforces strict zoom/coordinate
//! and payload-size bounds, sanitizes metadata fields to plain text, and fails closed
//! on missing, unreadable, or corrupt archives without logging host filesystem paths.

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

/// Maximum supported Web Mercator zoom level (`0..=22`).
pub const MAX_ZOOM: u8 = 22;
/// Maximum allowed tile payload size (4 MiB) to bound memory use on malformed archives.
pub const MAX_TILE_BYTES: usize = 4 * 1024 * 1024;
/// Cache-Control header emitted for authenticated tile responses (never `public`).
pub const TILE_CACHE_CONTROL: &str = "private, max-age=300";

const MAX_METADATA_ROWS: usize = 256;
const MAX_NAME_CHARS: usize = 96;
const MAX_ATTRIBUTION_CHARS: usize = 256;
const MAX_DESCRIPTION_CHARS: usize = 512;
const DEFAULT_BOUNDS: [f64; 4] = [-180.0, -85.051_129, 180.0, 85.051_129];

/// Supported MBTiles tile payload formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileFormat {
    Png,
    Jpeg,
    Webp,
    Pbf,
}

impl TileFormat {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::Webp),
            "pbf" | "mvt" => Some(Self::Pbf),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Pbf => "pbf",
        }
    }

    pub const fn extension(self) -> &'static str {
        self.as_str()
    }

    pub const fn content_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Pbf => "application/vnd.mapbox-vector-tile",
        }
    }

    pub const fn is_vector(self) -> bool {
        matches!(self, Self::Pbf)
    }
}

/// Validated, plain-text sanitized metadata from an `.mbtiles` archive.
#[derive(Clone, Debug, PartialEq)]
pub struct Metadata {
    pub name: String,
    pub format: TileFormat,
    pub bounds: [f64; 4],
    pub center: Option<[f64; 3]>,
    pub minzoom: u8,
    pub maxzoom: u8,
    pub attribution: String,
    pub description: Option<String>,
}

/// One fetched tile payload with detected HTTP representation headers.
#[derive(Debug, PartialEq, Eq)]
pub struct TilePayload {
    pub data: Vec<u8>,
    pub content_type: &'static str,
    pub gzip: bool,
}

/// Categorized tile lookup error mapped directly to HTTP status codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileError {
    /// Invalid zoom, coordinate, or path syntax (`400 Bad Request`).
    InvalidCoordinates,
    /// Valid coordinates with no tile stored in the archive (`404 Not Found`).
    NotFound,
    /// Archive missing, unreadable, corrupt, or tile oversized (`503 Service Unavailable`).
    Unavailable,
}

/// Read-only `.mbtiles` archive handle shared across browser-map worker threads.
pub struct MbTiles {
    path: PathBuf,
    metadata: Metadata,
    immutable: AtomicBool,
    degraded: AtomicBool,
}

impl MbTiles {
    /// Open and validate an `.mbtiles` archive at startup, failing closed on any error.
    pub fn open(path: &Path) -> io::Result<Self> {
        match Self::open_inner(path) {
            Ok(store) => {
                crate::audit::record("mbtiles_store", "configured", None, None);
                Ok(store)
            }
            Err(err) => {
                crate::audit::record("mbtiles_store", "open_failed", None, None);
                Err(err)
            }
        }
    }

    fn open_inner(path: &Path) -> io::Result<Self> {
        let canonical = fs::canonicalize(path).map_err(|_| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "--map-mbtiles archive could not be found or accessed",
            )
        })?;
        let file_meta = fs::metadata(&canonical).map_err(|_| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "--map-mbtiles archive could not be accessed",
            )
        })?;
        if !file_meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--map-mbtiles path must be a regular file",
            ));
        }

        let probe = Self {
            path: canonical,
            metadata: Metadata {
                name: String::new(),
                format: TileFormat::Png,
                bounds: DEFAULT_BOUNDS,
                center: None,
                minzoom: 0,
                maxzoom: MAX_ZOOM,
                attribution: String::new(),
                description: None,
            },
            immutable: AtomicBool::new(false),
            degraded: AtomicBool::new(false),
        };

        let metadata = probe.with_connection(read_and_validate_schema)?;
        Ok(Self { metadata, ..probe })
    }

    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// JSON metadata exposed to authenticated browser-map clients via `/map/tiles/metadata.json`
    /// and `/map/api/tracks` (`basemap`).
    pub fn metadata_json(&self) -> Value {
        let mut obj = json!({
            "name": self.metadata.name,
            "format": self.metadata.format.as_str(),
            "tileType": if self.metadata.format.is_vector() { "vector" } else { "raster" },
            "source": "mbtiles",
            "tiles": format!("/map/tiles/{{z}}/{{x}}/{{y}}.{}", self.metadata.format.extension()),
            "bounds": self.metadata.bounds,
            "minzoom": self.metadata.minzoom,
            "maxzoom": self.metadata.maxzoom,
            "attribution": self.metadata.attribution,
        });
        if let Some(center) = self.metadata.center {
            obj["center"] = json!(center);
        }
        if let Some(description) = &self.metadata.description {
            obj["description"] = json!(description);
        }
        obj
    }

    /// Parse `/map/tiles/{z}/{x}/{y}` or `/map/tiles/{z}/{x}/{y}.{ext}` strictly without
    /// shift overflow or path traversal.
    pub fn parse_tile_target(target: &str) -> Result<(u8, u32, u32), TileError> {
        let rest = target
            .strip_prefix("/map/tiles/")
            .ok_or(TileError::InvalidCoordinates)?;
        let mut parts = rest.split('/');
        let z_str = parts.next().ok_or(TileError::InvalidCoordinates)?;
        let x_str = parts.next().ok_or(TileError::InvalidCoordinates)?;
        let y_part = parts.next().ok_or(TileError::InvalidCoordinates)?;
        if parts.next().is_some() {
            return Err(TileError::InvalidCoordinates);
        }
        let y_str = match y_part.rsplit_once('.') {
            Some((digits, ext)) => {
                if !matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "pbf" | "mvt") {
                    return Err(TileError::InvalidCoordinates);
                }
                digits
            }
            None => y_part,
        };
        let z_u32 = parse_coord_digits(z_str)?;
        let z = u8::try_from(z_u32)
            .ok()
            .filter(|&zoom| zoom <= MAX_ZOOM)
            .ok_or(TileError::InvalidCoordinates)?;
        let x = parse_coord_digits(x_str)?;
        let y = parse_coord_digits(y_str)?;
        let limit = 1u64 << z;
        if u64::from(x) >= limit || u64::from(y) >= limit {
            return Err(TileError::InvalidCoordinates);
        }
        Ok((z, x, y))
    }

    /// Convert XYZ row `y` at zoom `z` (`0..=22`) into MBTiles TMS row `(1 << z) - 1 - y`.
    pub fn tms_y(z: u8, y: u32) -> Option<u64> {
        if z > MAX_ZOOM {
            return None;
        }
        let limit = 1u64 << z;
        let y64 = u64::from(y);
        (y64 < limit).then(|| limit - 1 - y64)
    }

    /// Fetch one tile by XYZ coordinates `(z, x, y)`, applying TMS row flip, size bounds,
    /// magic-byte content detection, and fail-closed runtime availability tracking.
    pub fn get_tile(&self, z: u8, x: u32, y: u32) -> Result<TilePayload, TileError> {
        if z > MAX_ZOOM {
            return Err(TileError::InvalidCoordinates);
        }
        let limit = 1u64 << z;
        if u64::from(x) >= limit {
            return Err(TileError::InvalidCoordinates);
        }
        let tms_y = Self::tms_y(z, y).ok_or(TileError::InvalidCoordinates)?;
        let max_bytes = MAX_TILE_BYTES as i64;
        let query_result = self.with_connection(|conn| {
            conn.query_row(
                "SELECT length(tile_data), CASE WHEN length(tile_data) <= ?4 THEN tile_data ELSE NULL END \
                 FROM tiles WHERE zoom_level = ?1 AND tile_column = ?2 AND tile_row = ?3 LIMIT 1",
                params![i64::from(z), i64::from(x), tms_y as i64, max_bytes],
                |row| {
                    let byte_len: Option<i64> = row.get(0)?;
                    let data: Option<Vec<u8>> = row.get(1)?;
                    Ok((byte_len, data))
                },
            )
            .optional()
            .map_err(wrap_sqlite_err)
        });
        match query_result {
            Ok(None) => {
                self.mark_healthy();
                Err(TileError::NotFound)
            }
            Ok(Some((Some(byte_len), Some(data))))
                if byte_len >= 0
                    && (byte_len as usize) <= MAX_TILE_BYTES
                    && data.len() <= MAX_TILE_BYTES =>
            {
                self.mark_healthy();
                let (content_type, gzip) = detect_tile_headers(&data, self.metadata.format);
                Ok(TilePayload {
                    data,
                    content_type,
                    gzip,
                })
            }
            Ok(Some(_)) | Err(_) => {
                self.mark_unavailable();
                Err(TileError::Unavailable)
            }
        }
    }

    fn mark_unavailable(&self) {
        if !self.degraded.swap(true, Ordering::AcqRel) {
            crate::audit::record("mbtiles_store", "unavailable", None, None);
        }
    }

    fn mark_healthy(&self) {
        self.degraded.store(false, Ordering::Release);
    }

    fn with_connection<T, F>(&self, op: F) -> io::Result<T>
    where
        F: Fn(&Connection) -> io::Result<T>,
    {
        let meta = fs::metadata(&self.path).map_err(|_| {
            io::Error::new(io::ErrorKind::NotFound, "mbtiles archive is unavailable")
        })?;
        if !meta.is_file() {
            return Err(io::Error::other("mbtiles archive is not a regular file"));
        }

        if self.immutable.load(Ordering::Acquire) {
            let conn = open_immutable(&self.path)?;
            return op(&conn);
        }

        match open_standard_readonly(&self.path) {
            Ok(conn) => match op(&conn) {
                Ok(value) => Ok(value),
                Err(err) if is_readonly_mount_io(&err) => {
                    let conn = open_immutable(&self.path)?;
                    let value = op(&conn)?;
                    self.immutable.store(true, Ordering::Release);
                    Ok(value)
                }
                Err(err) => Err(err),
            },
            Err(err) if is_readonly_mount_sqlite(&err) => {
                let conn = open_immutable(&self.path)?;
                let value = op(&conn)?;
                self.immutable.store(true, Ordering::Release);
                Ok(value)
            }
            Err(err) => Err(io::Error::other(format!("failed to open mbtiles: {err}"))),
        }
    }
}

fn open_standard_readonly(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA query_only = ON;")?;
    Ok(conn)
}

fn open_immutable(path: &Path) -> io::Result<Connection> {
    let uri = sqlite_immutable_uri(path)?;
    let conn = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| io::Error::other(format!("failed to open immutable mbtiles: {e}")))?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(|e| io::Error::other(e.to_string()))?;
    conn.execute_batch("PRAGMA query_only = ON;")
        .map_err(|e| io::Error::other(e.to_string()))?;
    Ok(conn)
}

fn sqlite_immutable_uri(path: &Path) -> io::Result<String> {
    let raw = path
        .to_str()
        .ok_or_else(|| io::Error::other("non-UTF-8 --map-mbtiles path"))?;
    let mut uri = String::with_capacity(raw.len() + 32);
    uri.push_str("file:");
    for ch in raw.chars() {
        match ch {
            '%' => uri.push_str("%25"),
            '?' => uri.push_str("%3F"),
            '#' => uri.push_str("%23"),
            other => uri.push(other),
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    Ok(uri)
}

fn is_readonly_mount_sqlite(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(inner, _)
            if matches!(
                inner.code,
                ErrorCode::CannotOpen | ErrorCode::ReadOnly | ErrorCode::SystemIoFailure
            )
    )
}

fn is_readonly_mount_io(err: &io::Error) -> bool {
    err.get_ref()
        .and_then(|inner| inner.downcast_ref::<rusqlite::Error>())
        .is_some_and(is_readonly_mount_sqlite)
}

fn wrap_sqlite_err(err: rusqlite::Error) -> io::Error {
    io::Error::other(err)
}

fn read_and_validate_schema(conn: &Connection) -> io::Result<Metadata> {
    let mut table_stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name IN ('metadata', 'tiles')",
        )
        .map_err(wrap_sqlite_err)?;
    let found: Vec<String> = table_stmt
        .query_map([], |row| row.get(0))
        .map_err(wrap_sqlite_err)?
        .collect::<Result<_, _>>()
        .map_err(wrap_sqlite_err)?;
    if !found.iter().any(|t| t == "metadata") || !found.iter().any(|t| t == "tiles") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "--map-mbtiles archive is missing required metadata or tiles table",
        ));
    }

    // Validate the expected MBTiles tiles columns without scanning the table.
    let _: Option<Vec<u8>> = conn
        .query_row(
            "SELECT tile_data FROM tiles WHERE zoom_level = -1 AND tile_column = -1 AND tile_row = -1 LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(wrap_sqlite_err)?;

    let mut meta_stmt = conn
        .prepare("SELECT name, value FROM metadata LIMIT ?1")
        .map_err(wrap_sqlite_err)?;
    let rows = meta_stmt
        .query_map([MAX_METADATA_ROWS as i64], |row| {
            let key: String = row.get(0)?;
            let val: Option<String> = row.get(1)?;
            Ok((key, val.unwrap_or_default()))
        })
        .map_err(wrap_sqlite_err)?;
    let mut map = HashMap::new();
    for row in rows {
        let (k, v) = row.map_err(wrap_sqlite_err)?;
        map.insert(k.trim().to_ascii_lowercase(), v);
    }

    let format = map
        .get("format")
        .and_then(|v| TileFormat::parse(v))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "--map-mbtiles metadata has a missing or unsupported format (expected png, jpg, webp, or pbf)",
            )
        })?;

    let name = map
        .get("name")
        .map(|v| sanitize_plain_text(v, MAX_NAME_CHARS))
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "Offline MBTiles".to_owned());

    let attribution = map
        .get("attribution")
        .map(|v| sanitize_plain_text(v, MAX_ATTRIBUTION_CHARS))
        .unwrap_or_default();

    let description = map
        .get("description")
        .map(|v| sanitize_plain_text(v, MAX_DESCRIPTION_CHARS))
        .filter(|v| !v.is_empty());

    let bounds = match map
        .get("bounds")
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
    {
        Some(raw) => parse_bounds(raw)?,
        None => DEFAULT_BOUNDS,
    };

    let center = match map
        .get("center")
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
    {
        Some(raw) => Some(parse_center(raw)?),
        None => None,
    };

    let (min_tile_zoom, max_tile_zoom): (Option<i64>, Option<i64>) = conn
        .query_row(
            "SELECT MIN(zoom_level), MAX(zoom_level) FROM tiles",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(wrap_sqlite_err)?;

    let minzoom = match map
        .get("minzoom")
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
    {
        Some(raw) => parse_zoom(raw, "minzoom")?,
        None => min_tile_zoom
            .and_then(|z| u8::try_from(z).ok())
            .map(|z| z.min(MAX_ZOOM))
            .unwrap_or(0),
    };
    let maxzoom = match map
        .get("maxzoom")
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
    {
        Some(raw) => parse_zoom(raw, "maxzoom")?,
        None => max_tile_zoom
            .and_then(|z| u8::try_from(z).ok())
            .map(|z| z.min(MAX_ZOOM))
            .unwrap_or(MAX_ZOOM),
    };
    if minzoom > maxzoom {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "--map-mbtiles metadata minzoom cannot exceed maxzoom",
        ));
    }

    Ok(Metadata {
        name,
        format,
        bounds,
        center,
        minzoom,
        maxzoom,
        attribution,
        description,
    })
}

fn parse_coord_digits(raw: &str) -> Result<u32, TileError> {
    if raw.is_empty() || raw.len() > 7 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(TileError::InvalidCoordinates);
    }
    raw.parse().map_err(|_| TileError::InvalidCoordinates)
}

fn parse_zoom(raw: &str, field: &str) -> io::Result<u8> {
    let parsed: u8 = raw.parse().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("--map-mbtiles metadata has invalid {field}"),
        )
    })?;
    if parsed > MAX_ZOOM {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("--map-mbtiles metadata {field} exceeds {MAX_ZOOM}"),
        ));
    }
    Ok(parsed)
}

fn parse_bounds(raw: &str) -> io::Result<[f64; 4]> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "--map-mbtiles metadata has invalid bounds",
        )
    };
    let parts: Vec<f64> = raw
        .split(',')
        .map(|p| p.trim().parse::<f64>().ok())
        .collect::<Option<_>>()
        .ok_or_else(invalid)?;
    let [west, south, east, north] = parts[..] else {
        return Err(invalid());
    };
    if !west.is_finite()
        || !south.is_finite()
        || !east.is_finite()
        || !north.is_finite()
        || !(-180.0..=180.0).contains(&west)
        || !(-180.0..=180.0).contains(&east)
        || !(-90.0..=90.0).contains(&south)
        || !(-90.0..=90.0).contains(&north)
        || west >= east
        || south >= north
    {
        return Err(invalid());
    }
    Ok([west, south, east, north])
}

fn parse_center(raw: &str) -> io::Result<[f64; 3]> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "--map-mbtiles metadata has invalid center",
        )
    };
    let parts: Vec<f64> = raw
        .split(',')
        .map(|p| p.trim().parse::<f64>().ok())
        .collect::<Option<_>>()
        .ok_or_else(invalid)?;
    let [lon, lat, zoom] = parts[..] else {
        return Err(invalid());
    };
    if !lon.is_finite()
        || !lat.is_finite()
        || !zoom.is_finite()
        || !(-180.0..=180.0).contains(&lon)
        || !(-90.0..=90.0).contains(&lat)
        || !(0.0..=f64::from(MAX_ZOOM)).contains(&zoom)
    {
        return Err(invalid());
    }
    Ok([lon, lat, zoom])
}

/// Strip HTML tags (including `<script>` and `<style>` blocks), angle brackets, and
/// control characters so metadata strings are guaranteed safe plain text (zero XSS).
pub fn sanitize_plain_text(raw: &str, max_chars: usize) -> String {
    let stripped_blocks = strip_element_block(&strip_element_block(raw, "script"), "style");
    let mut no_tags = String::with_capacity(stripped_blocks.len());
    let mut in_tag = false;
    for ch in stripped_blocks.chars() {
        match ch {
            '<' => {
                in_tag = true;
                no_tags.push(' ');
            }
            '>' => {
                in_tag = false;
                no_tags.push(' ');
            }
            c if in_tag => {
                let _ = c;
            }
            c if c.is_control() => no_tags.push(' '),
            c => no_tags.push(c),
        }
    }
    let mut collapsed = String::with_capacity(no_tags.len().min(max_chars * 4));
    let mut count = 0usize;
    let mut prev_space = true;
    for ch in no_tags.chars() {
        if ch.is_whitespace() {
            if !prev_space && count < max_chars {
                collapsed.push(' ');
                count += 1;
                prev_space = true;
            }
        } else {
            if count >= max_chars {
                break;
            }
            collapsed.push(ch);
            count += 1;
            prev_space = false;
        }
    }
    collapsed.trim_end().to_owned()
}

fn strip_element_block(input: &str, tag: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}");
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while cursor < input.len() {
        let Some(rel_start) = lower[cursor..].find(&open) else {
            out.push_str(&input[cursor..]);
            break;
        };
        let start = cursor + rel_start;
        // Confirm tag boundary so `<scripting>` is not misidentified as `<script>`.
        let after_open = start + open.len();
        let boundary = lower.as_bytes().get(after_open).copied();
        if !matches!(
            boundary,
            None | Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r')
        ) {
            out.push_str(&input[cursor..after_open]);
            cursor = after_open;
            continue;
        }
        out.push_str(&input[cursor..start]);
        if let Some(rel_close) = lower[after_open..].find(&close) {
            let close_pos = after_open + rel_close + close.len();
            if let Some(rel_gt) = lower[close_pos..].find('>') {
                cursor = close_pos + rel_gt + 1;
            } else {
                break;
            }
        } else {
            break;
        }
    }
    out
}

/// Detect tile `Content-Type` and whether `Content-Encoding: gzip` applies from magic bytes
/// and archive `metadata.format`.
pub fn detect_tile_headers(bytes: &[u8], declared: TileFormat) -> (&'static str, bool) {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        return ("image/png", false);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return ("image/jpeg", false);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return ("image/webp", false);
    }
    let is_gzip = bytes.starts_with(&[0x1F, 0x8B]);
    if declared.is_vector() {
        return ("application/vnd.mapbox-vector-tile", is_gzip);
    }
    (declared.content_type(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tms_row_flip_and_bounds_avoid_shift_overflow() {
        assert_eq!(MbTiles::tms_y(0, 0), Some(0));
        assert_eq!(MbTiles::tms_y(0, 1), None);
        assert_eq!(MbTiles::tms_y(1, 0), Some(1));
        assert_eq!(MbTiles::tms_y(1, 1), Some(0));
        assert_eq!(MbTiles::tms_y(12, 1606), Some((1u64 << 12) - 1 - 1606));
        assert_eq!(MbTiles::tms_y(22, 0), Some((1u64 << 22) - 1));
        assert_eq!(MbTiles::tms_y(22, (1u32 << 22) - 1), Some(0));
        assert_eq!(MbTiles::tms_y(22, 1u32 << 22), None);
        assert_eq!(MbTiles::tms_y(23, 0), None);
        assert_eq!(MbTiles::tms_y(u8::MAX, 0), None);
    }

    #[test]
    fn parse_tile_target_accepts_xyz_with_or_without_extension_and_rejects_bad_coords() {
        assert_eq!(
            MbTiles::parse_tile_target("/map/tiles/0/0/0"),
            Ok((0, 0, 0))
        );
        assert_eq!(
            MbTiles::parse_tile_target("/map/tiles/12/789/1606.png"),
            Ok((12, 789, 1606))
        );
        assert_eq!(
            MbTiles::parse_tile_target("/map/tiles/14/100/200.pbf"),
            Ok((14, 100, 200))
        );
        assert_eq!(
            MbTiles::parse_tile_target("/map/tiles/22/4194303/4194303.webp"),
            Ok((22, 4_194_303, 4_194_303))
        );
        for bad in [
            "/map/tiles/23/0/0",
            "/map/tiles/99/0/0",
            "/map/tiles/0/1/0",
            "/map/tiles/0/0/1",
            "/map/tiles/10/1024/0.png",
            "/map/tiles/10/0/1024.png",
            "/map/tiles/12/789/1606.svg",
            "/map/tiles/12/789/1606.",
            "/map/tiles/12/-1/1606",
            "/map/tiles/12/+1/1606",
            "/map/tiles/12/789/1606/extra",
            "/map/tiles/12/../1606.png",
            "/map/tiles/",
        ] {
            assert_eq!(
                MbTiles::parse_tile_target(bad),
                Err(TileError::InvalidCoordinates),
                "expected invalid coords for {bad}"
            );
        }
    }

    #[test]
    fn sanitize_plain_text_strips_html_scripts_and_controls() {
        assert_eq!(
            sanitize_plain_text(
                r#"<a href="javascript:alert(1)">© OpenStreetMap</a> <script>alert(2)</script> contributors"#,
                256
            ),
            "© OpenStreetMap contributors"
        );
        assert_eq!(
            sanitize_plain_text(
                "<STYLE>body{display:none}</STYLE>USGS\t\nTopo <img src=x onerror=alert(1)>",
                256
            ),
            "USGS Topo"
        );
        assert_eq!(sanitize_plain_text("Safe <unclosed tag", 256), "Safe");
        assert_eq!(sanitize_plain_text("abcdef", 4), "abcd");
    }

    #[test]
    fn detect_tile_headers_identifies_magic_bytes_and_gzip_pbf() {
        assert_eq!(
            detect_tile_headers(
                &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00],
                TileFormat::Png
            ),
            ("image/png", false)
        );
        assert_eq!(
            detect_tile_headers(&[0xFF, 0xD8, 0xFF, 0xE0], TileFormat::Jpeg),
            ("image/jpeg", false)
        );
        assert_eq!(
            detect_tile_headers(b"RIFF\x24\x00\x00\x00WEBPVP8 ", TileFormat::Webp),
            ("image/webp", false)
        );
        assert_eq!(
            detect_tile_headers(&[0x1F, 0x8B, 0x08, 0x00], TileFormat::Pbf),
            ("application/vnd.mapbox-vector-tile", true)
        );
        assert_eq!(
            detect_tile_headers(&[0x1A, 0x05, 0x77, 0x61], TileFormat::Pbf),
            ("application/vnd.mapbox-vector-tile", false)
        );
    }
}
