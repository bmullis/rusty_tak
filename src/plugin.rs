//! Locally provisioned, inert ATAK plugin downloads. Never loads APK code.
use crate::{
    device,
    https::{Request, Response},
};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

pub const MAX_ARTIFACT_BYTES: usize = 16 * 1024 * 1024;
const MAX_ICON_BYTES: usize = 256 * 1024;
const MAX_STORE_BYTES: usize = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 128;
fn error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

#[derive(Clone)]
pub struct Store {
    path: PathBuf,
}

pub(crate) struct Summary {
    pub filename: String,
    pub package: String,
    pub name: String,
    pub version: String,
    pub revision: u64,
    pub channel: String,
    pub repository: String,
    pub description: String,
    pub tak_prerequisite: String,
    pub min_sdk: u64,
    pub hash: String,
    pub size_bytes: i64,
    pub icon_bytes: i64,
}

fn token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn field<'a>(v: &'a Value, key: &str) -> io::Result<&'a str> {
    let s = v[key]
        .as_str()
        .ok_or_else(|| error(format!("missing string {key}")))?;
    // ATAK's index reader splits literal commas, so do not emit CSV quoting.
    if s.is_empty() || s.len() > 512 || s.chars().any(|c| c.is_control() || c == ',') {
        return Err(error(format!("invalid {key}")));
    }
    Ok(s)
}
fn metadata(v: &Value) -> io::Result<()> {
    for key in ["repository", "channel", "package", "filename"] {
        if !token(field(v, key)?) {
            return Err(error(format!("invalid {key}")));
        }
    }
    if !field(v, "filename")?.ends_with(".apk") {
        return Err(error("filename must end in .apk"));
    }
    for key in [
        "name",
        "version",
        "description",
        "tak_prerequisite",
        "sha256",
    ] {
        field(v, key)?;
    }
    if !field(v, "tak_prerequisite")?.starts_with("com.atakmap.app@") {
        return Err(error("explicit TAK prerequisite required"));
    }
    for key in ["revision", "min_sdk"] {
        if !v[key]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= i32::MAX as u64)
        {
            return Err(error(format!("invalid {key}")));
        }
    }
    Ok(())
}

/// Validate all ZIP member paths and bounded decompressed content, without
/// extracting files or interpreting/executing DEX, native libraries or manifests.
fn validate_apk(bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() > MAX_ARTIFACT_BYTES {
        return Err(error("APK size limit"));
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(error)?;
    if zip.is_empty() || zip.len() > 4096 {
        return Err(error("APK member limit"));
    }
    let mut names = BTreeSet::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut member = zip.by_index(i).map_err(error)?;
        let name = member
            .name()
            .map_err(|_| error("invalid APK member encoding"))?
            .into_owned();
        if std::str::from_utf8(member.name_raw()).ok() != Some(name.as_str())
            || member.name_raw().contains(&0)
        {
            return Err(error("invalid APK member encoding"));
        }
        if member.enclosed_name().is_none()
            || name.len() > 512
            || name.contains(['\\', ':'])
            || name.chars().any(char::is_control)
            || name.split('/').any(|s| s == ".." || s == ".")
            || !names.insert(name)
            || member
                .unix_mode()
                .is_some_and(|m| !matches!(m & 0o170000, 0 | 0o100000 | 0o040000))
        {
            return Err(error("unsafe APK member"));
        }
        total = total
            .checked_add(member.size())
            .ok_or_else(|| error("APK expansion limit"))?;
        if total > MAX_STORE_BYTES as u64 {
            return Err(error("APK expansion limit"));
        }
        // Reading through the ZIP reader also verifies decompression and CRC.
        let count = io::copy(
            &mut member.by_ref().take(MAX_STORE_BYTES as u64 + 1),
            &mut io::sink(),
        )?;
        if count != member.size() {
            return Err(error("invalid APK member size"));
        }
    }
    if !names.contains("AndroidManifest.xml") {
        return Err(error("missing APK manifest"));
    }
    Ok(())
}

impl Store {
    pub fn init(path: &Path) -> io::Result<Self> {
        let db = Connection::open(path).map_err(error)?;
        db.execute_batch("BEGIN IMMEDIATE; CREATE TABLE IF NOT EXISTS plugin_schema(version INTEGER PRIMARY KEY CHECK(version=1)); INSERT OR IGNORE INTO plugin_schema VALUES(1); CREATE TABLE IF NOT EXISTS plugins(filename TEXT PRIMARY KEY, channel TEXT NOT NULL, repository TEXT NOT NULL, metadata TEXT NOT NULL, artifact BLOB NOT NULL, icon BLOB NOT NULL); COMMIT;").map_err(error)?;
        Self::open(path)
    }
    pub fn open(path: &Path) -> io::Result<Self> {
        let store = Self {
            path: path.canonicalize()?,
        };
        store.connect(false)?;
        Ok(store)
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    fn connect(&self, write: bool) -> io::Result<Connection> {
        let db = Connection::open_with_flags(
            &self.path,
            if write {
                OpenFlags::SQLITE_OPEN_READ_WRITE
            } else {
                OpenFlags::SQLITE_OPEN_READ_ONLY
            },
        )
        .map_err(error)?;
        if write {
            let page_size: i64 = db
                .query_row("PRAGMA page_size", [], |r| r.get(0))
                .map_err(error)?;
            db.pragma_update(None, "max_page_count", (128 * 1024 * 1024) / page_size)
                .map_err(error)?;
        }
        db.busy_timeout(Duration::from_millis(100)).map_err(error)?;
        let version: i64 = db
            .query_row("SELECT version FROM plugin_schema", [], |r| r.get(0))
            .map_err(error)?;
        if version != 1 {
            return Err(error("unsupported plugin schema"));
        }
        db.prepare("SELECT filename,channel,repository,metadata,artifact,icon FROM plugins")
            .map_err(error)?;
        Ok(db)
    }
    pub fn publish(&self, meta: &Value, artifact: &[u8], icon: &[u8]) -> io::Result<()> {
        metadata(meta)?;
        validate_apk(artifact)?;
        if device::identity(artifact) != field(meta, "sha256")? {
            return Err(error("APK digest does not match operator pin"));
        }
        if icon.len() > MAX_ICON_BYTES || !icon.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err(error("bounded PNG icon required"));
        }
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(error)?;
        let (count, bytes): (i64, i64) = tx.query_row("SELECT count(*), coalesce(sum(length(artifact)+length(icon)+length(metadata)),0) FROM plugins WHERE filename!=?1", [field(meta,"filename")?], |r| Ok((r.get(0)?,r.get(1)?))).map_err(error)?;
        let text = meta.to_string();
        if text.len() > 8192
            || count >= MAX_ENTRIES as i64
            || bytes as usize + artifact.len() + icon.len() + text.len() > MAX_STORE_BYTES
        {
            return Err(error("plugin catalog capacity exceeded"));
        }
        tx.execute("INSERT INTO plugins VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(filename) DO UPDATE SET channel=excluded.channel,repository=excluded.repository,metadata=excluded.metadata,artifact=excluded.artifact,icon=excluded.icon", params![field(meta,"filename")?,field(meta,"channel")?,field(meta,"repository")?,text,artifact,icon]).map_err(error)?;
        tx.commit().map_err(error)?;
        crate::audit::record("plugin_catalog", "published", None, None);
        Ok(())
    }
    pub fn remove(&self, filename: &str) -> io::Result<()> {
        self.connect(true)?
            .execute("DELETE FROM plugins WHERE filename=?1", [filename])
            .map_err(error)?;
        crate::audit::record("plugin_catalog", "removed", None, None);
        Ok(())
    }
    pub(crate) fn count(&self) -> io::Result<i64> {
        self.connect(false)?
            .query_row("SELECT COUNT(*) FROM plugins", [], |r| r.get(0))
            .map_err(error)
    }
    pub(crate) fn list(&self) -> io::Result<Vec<Summary>> {
        let db = self.connect(false)?;
        let mut stmt = db
            .prepare(
                "SELECT filename, channel, repository, metadata, length(artifact), length(icon)
                 FROM plugins
                 ORDER BY filename
                 LIMIT 256",
            )
            .map_err(error)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .map_err(error)?;
        let mut out = Vec::new();
        for row in rows {
            let (filename, channel, repository, text, size_bytes, icon_bytes) =
                row.map_err(error)?;
            let meta: Value = serde_json::from_str(&text).map_err(error)?;
            metadata(&meta)?;
            out.push(Summary {
                filename,
                package: field(&meta, "package")?.to_owned(),
                name: field(&meta, "name")?.to_owned(),
                version: field(&meta, "version")?.to_owned(),
                revision: meta["revision"].as_u64().unwrap_or(0),
                channel,
                repository,
                description: field(&meta, "description")?.to_owned(),
                tak_prerequisite: field(&meta, "tak_prerequisite")?.to_owned(),
                min_sdk: meta["min_sdk"].as_u64().unwrap_or(0),
                hash: field(&meta, "sha256")?.to_owned(),
                size_bytes,
                icon_bytes,
            });
        }
        Ok(out)
    }
    pub fn route(&self, devices: &device::Store, request: &Request) -> Response {
        match self.execute(devices, request) {
            Ok(r) => r,
            Err(_) => Response::empty(503),
        }
    }
    fn execute(&self, devices: &device::Store, request: &Request) -> io::Result<Response> {
        let identity = match request.authorized_device(devices) {
            Ok(id) => id,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                return Ok(Response::empty(if request.verified_client_leaf.is_none() {
                    401
                } else {
                    403
                }));
            }
            Err(e) => return Err(e),
        };
        if !matches!(request.method.as_str(), "GET" | "HEAD") {
            return Ok(Response::empty(405));
        }
        let path = request.target.split('?').next().unwrap_or("");
        let Some(tail) = path.strip_prefix("/api/packages/") else {
            return Ok(Response::empty(404));
        };
        let parts: Vec<_> = tail.split('/').collect();
        if parts.is_empty() || parts.len() > 2 || parts.iter().any(|s| !token(s)) {
            return Ok(Response::empty(404));
        }
        let name = parts[parts.len() - 1];
        let version = (parts.len() == 2).then_some(parts[0]);
        // Attach the read-only catalog to current device policy: each SELECT
        // checks enabled state and receive grants together with catalog data.
        self.connect(false)?;
        let db = devices.connect(false)?;
        let uri = format!(
            "file:{}?mode=ro",
            self.path
                .to_string_lossy()
                .bytes()
                .map(|b| format!("%{b:02X}"))
                .collect::<String>()
        );
        db.execute("ATTACH DATABASE ?1 AS catalog", [uri])
            .map_err(error)?;
        let mut statement = db.prepare("SELECT p.metadata,p.artifact,p.icon FROM catalog.plugins p WHERE EXISTS(SELECT 1 FROM memberships m JOIN devices d ON d.id=m.device JOIN channels c ON c.name=m.channel WHERE d.id=?1 AND d.enabled=1 AND m.receive=1 AND m.channel=p.channel) AND (?2 IS NULL OR p.repository=?2) AND (?3 IS NULL OR p.filename=?3) AND length(p.artifact)<=?4 AND length(p.icon)<=?5 AND length(p.metadata)<=8192 ORDER BY p.filename LIMIT 129").map_err(error)?;
        let is_index = name == "product.infz" || name == "repositories.inf";
        // Match reference artifact lookup: a version prefix filters indexes only.
        let rows = statement
            .query_map(
                params![
                    identity,
                    if is_index { version } else { None },
                    if is_index { None } else { Some(name) },
                    MAX_ARTIFACT_BYTES as i64,
                    MAX_ICON_BYTES as i64
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                    ))
                },
            )
            .map_err(error)?;
        let mut entries = Vec::new();
        let mut total = 0;
        for row in rows {
            let (text, artifact, icon) = row.map_err(error)?;
            total += text.len() + artifact.len() + icon.len();
            if total > MAX_STORE_BYTES || entries.len() >= MAX_ENTRIES {
                return Err(error("catalog bounds exceeded"));
            }
            let meta: Value = serde_json::from_str(&text).map_err(error)?;
            metadata(&meta)?;
            if device::identity(&artifact) != field(&meta, "sha256")? {
                return Err(error("stored APK digest mismatch"));
            }
            entries.push((meta, artifact, icon));
        }
        if entries.is_empty() {
            return Ok(Response::empty(404));
        }
        let mut response = Response::empty(200);
        if name == "repositories.inf" && version.is_none() {
            let versions: BTreeSet<_> = entries
                .iter()
                .map(|(m, _, _)| m["repository"].as_str().unwrap())
                .collect();
            response.content_type = "text/plain; charset=utf-8";
            response.body =
                format!("{}\n", versions.into_iter().collect::<Vec<_>>().join("\n")).into_bytes();
        } else if name == "product.infz" {
            let mut csv = String::new();
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            let mut icons = BTreeSet::new();
            for (m, artifact, icon) in &entries {
                let icon_name = format!("{}-{}.png", field(m, "package")?, device::identity(icon));
                if icons.insert(icon_name.clone()) {
                    zip.start_file(&icon_name, options).map_err(error)?;
                    zip.write_all(icon)?;
                }
                csv.push_str(&format!(
                    "Android,plugin,{},{},{},{},{},{},{},{},{},{},{}\r\n",
                    field(m, "package")?,
                    field(m, "name")?,
                    field(m, "version")?,
                    m["revision"],
                    field(m, "filename")?,
                    icon_name,
                    field(m, "description")?,
                    device::identity(artifact),
                    m["min_sdk"],
                    field(m, "tak_prerequisite")?,
                    artifact.len()
                ));
            }
            zip.start_file("product.inf", options).map_err(error)?;
            zip.write_all(csv.as_bytes())?;
            response.body = zip.finish().map_err(error)?.into_inner();
            response.content_type = "application/zip";
        } else if !is_index {
            response.body = entries.remove(0).1;
            response.content_type = "application/vnd.android.package-archive";
            response
                .headers
                .push(("ETag", format!("\"{}\"", device::identity(&response.body))));
            response.headers.push(("Accept-Ranges", "bytes".into()));
            if request.method == "GET"
                && let Some(range) = request.header("range")
            {
                let size = response.body.len();
                let Some((start, end)) = byte_range(range, size) else {
                    let mut r = Response::empty(416);
                    r.headers.push(("Content-Range", format!("bytes */{size}")));
                    return Ok(r);
                };
                response.status = 206;
                response
                    .headers
                    .push(("Content-Range", format!("bytes {start}-{end}/{size}")));
                response.body = response.body[start..=end].to_vec();
            }
        } else {
            return Ok(Response::empty(404));
        }
        Ok(response)
    }
}

fn byte_range(value: &str, size: usize) -> Option<(usize, usize)> {
    let (a, b) = value.strip_prefix("bytes=")?.split_once('-')?;
    if a.is_empty() {
        let n = b.parse::<usize>().ok()?;
        return (n > 0).then_some((size.saturating_sub(n), size - 1));
    }
    let start = a.parse::<usize>().ok()?;
    let end = if b.is_empty() {
        size - 1
    } else {
        b.parse::<usize>().ok()?.min(size - 1)
    };
    (start <= end && start < size).then_some((start, end))
}

fn read_bounded(path: &str, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(error("input size limit"));
    }
    Ok(bytes)
}
pub fn command(args: &[String]) -> io::Result<()> {
    let usage = "plugin init --store PATH; plugin publish --store PATH --metadata JSON --file APK --icon PNG; plugin remove --store PATH --filename NAME";
    if args.len() < 3 || args[1] != "--store" {
        return Err(error(usage));
    }
    let path = Path::new(&args[2]);
    match (args[0].as_str(), args.len()) {
        ("init", 3) => {
            Store::init(path)?;
        }
        ("remove", 5) if args[3] == "--filename" => Store::open(path)?.remove(&args[4])?,
        ("publish", 9) if args[3] == "--metadata" && args[5] == "--file" && args[7] == "--icon" => {
            let meta = serde_json::from_slice(&read_bounded(&args[4], 8192)?).map_err(error)?;
            Store::open(path)?.publish(
                &meta,
                &read_bounded(&args[6], MAX_ARTIFACT_BYTES)?,
                &read_bounded(&args[8], MAX_ICON_BYTES)?,
            )?;
        }
        _ => return Err(error(usage)),
    }
    Ok(())
}
