//! Static map UI assets, offline raster basemap directory, and `.mbtiles` tile serving.
use super::{
    BrowserMap,
    gate::{AuthenticatedCtx, json_response},
};
use crate::https::Response;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

const MAX_ASSET_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TILE_BYTES: u64 = 1024 * 1024;
const MAX_BASEMAP_ZOOM: u8 = 20;

/// Pre-loaded UI bundle, optional external tile URL, and optional local raster basemap.
pub(super) struct MapAssets {
    assets: HashMap<String, (&'static str, Vec<u8>)>,
    pub(super) tiles: Option<String>,
    pub(super) basemap: Option<Basemap>,
    pub(super) csp: String,
}

impl MapAssets {
    pub(super) fn load(
        build: &Path,
        tiles: Option<&str>,
        basemap: Option<&Path>,
        has_mbtiles: bool,
    ) -> io::Result<Self> {
        if usize::from(tiles.is_some()) + usize::from(basemap.is_some()) + usize::from(has_mbtiles)
            > 1
        {
            return Err(io::Error::other(
                "choose at most one of --map-tiles, --map-basemap, or --map-mbtiles",
            ));
        }
        let basemap = basemap.map(Basemap::open).transpose()?;
        let origin = tiles.map(tile_origin).transpose()?;
        let origin = origin
            .as_deref()
            .map(|origin| format!(" {origin}"))
            .unwrap_or_default();
        let csp = format!(
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:{origin}; media-src 'self'; connect-src 'self'{origin}; worker-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
        );
        let mut assets = HashMap::from([(
            "/map/".into(),
            (
                "text/html; charset=utf-8",
                load_file(&build.join("index.html"), MAX_ASSET_BYTES)?,
            ),
        )]);
        let mut bytes = assets["/map/"].1.len() as u64;
        for file in fs::read_dir(build.join("assets"))? {
            let file = file?;
            let name = file.file_name();
            let name = name.to_str().filter(|name| {
                name.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            });
            if let Some((name, mime)) = name.and_then(|name| {
                let mime = match name.rsplit_once('.')?.1 {
                    "js" | "mjs" => "text/javascript; charset=utf-8",
                    "css" => "text/css; charset=utf-8",
                    _ => return None,
                };
                Some((name, mime))
            }) {
                let asset = load_file(&file.path(), MAX_ASSET_BYTES)?;
                bytes += asset.len() as u64;
                if bytes > MAX_ASSET_BYTES {
                    return Err(io::Error::other("browser map assets exceed 8 MiB"));
                }
                assets.insert(format!("/map/assets/{name}"), (mime, asset));
            }
        }
        if !assets.keys().any(|path| path.ends_with(".js"))
            || !assets.keys().any(|path| path.ends_with(".css"))
        {
            return Err(io::Error::other("browser map build is missing JS or CSS"));
        }
        Ok(Self {
            assets,
            tiles: tiles.map(str::to_owned),
            basemap,
            csp,
        })
    }

    pub(super) fn client_basemap(
        &self,
        mbtiles: Option<&crate::mbtiles::MbTiles>,
    ) -> Option<Value> {
        self.basemap
            .as_ref()
            .map(|b| b.client.clone())
            .or_else(|| mbtiles.map(|m| m.metadata_json()))
    }
}

/// Raster tiles prepared by the operator and served only to admitted devices.
pub(super) struct Basemap {
    directory: PathBuf,
    extension: &'static str,
    content_type: &'static str,
    min_zoom: u8,
    max_zoom: u8,
    client: Value,
}

impl Basemap {
    fn open(directory: &Path) -> io::Result<Self> {
        let invalid = |field: &str| {
            io::Error::other(format!(
                "--map-basemap metadata.json has a missing or invalid {field}"
            ))
        };
        let directory = directory.canonicalize()?;
        let metadata: Value =
            serde_json::from_slice(&load_file(&directory.join("metadata.json"), 64 * 1024)?)
                .map_err(|_| invalid("JSON document"))?;
        let text = |field: &str, limit: usize| {
            metadata[field]
                .as_str()
                .filter(|v| !v.trim().is_empty() && v.len() <= limit)
                .filter(|v| !v.chars().any(char::is_control))
                .ok_or_else(|| invalid(field))
        };
        let zoom = |field: &str| {
            metadata[field]
                .as_u64()
                .filter(|z| *z <= u64::from(MAX_BASEMAP_ZOOM))
                .map(|z| z as u8)
                .ok_or_else(|| invalid(field))
        };
        let (min_zoom, max_zoom) = (zoom("minzoom")?, zoom("maxzoom")?);
        let bounds: Vec<f64> = metadata["bounds"]
            .as_array()
            .map(|b| b.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        let [west, south, east, north] = bounds[..] else {
            return Err(invalid("bounds"));
        };
        if min_zoom > max_zoom
            || !(-180.0..=180.0).contains(&west)
            || !(-180.0..=180.0).contains(&east)
            || !(-85.06..=85.06).contains(&south)
            || !(-85.06..=85.06).contains(&north)
            || west >= east
            || south >= north
        {
            return Err(invalid("zoom range or bounds"));
        }
        let (extension, content_type) = match metadata["format"].as_str() {
            Some("png") => ("png", "image/png"),
            Some("jpg") => ("jpg", "image/jpeg"),
            _ => return Err(invalid("format")),
        };
        let client = json!({
            "name": text("name", 96)?,
            "attribution": text("attribution", 256)?,
            "tiles": format!("/map/basemap/{{z}}/{{x}}/{{y}}.{extension}"),
            "bounds": [west, south, east, north],
            "minzoom": min_zoom,
            "maxzoom": max_zoom,
        });
        Ok(Self {
            directory,
            extension,
            content_type,
            min_zoom,
            max_zoom,
            client,
        })
    }

    /// Resolves only `/map/basemap/{z}/{x}/{y}.{ext}` with in-range integers.
    fn tile(&self, target: &str) -> Option<PathBuf> {
        let rest = target.strip_prefix("/map/basemap/")?;
        let (rest, extension) = rest.rsplit_once('.')?;
        let parts: Vec<u32> = rest
            .split('/')
            .map(|part| {
                (!part.is_empty() && part.len() <= 7 && part.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| part.parse().ok())
                    .flatten()
            })
            .collect::<Option<_>>()?;
        let [z, x, y] = parts[..] else {
            return None;
        };
        let z = u8::try_from(z).ok()?;
        if extension != self.extension
            || !(self.min_zoom..=self.max_zoom).contains(&z)
            || x >= 1 << z
            || y >= 1 << z
        {
            return None;
        }
        Some(
            self.directory
                .join(z.to_string())
                .join(x.to_string())
                .join(format!("{y}.{}", self.extension)),
        )
    }
}

pub(super) fn handle_mbtiles_metadata(map: &BrowserMap) -> Response {
    match map.stores.mbtiles() {
        Some(mbtiles) => json_response(200, mbtiles.metadata_json()),
        None => Response::empty(404),
    }
}

pub(super) fn handle_mbtiles_tile(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let Some(mbtiles) = map.stores.mbtiles() else {
        return Response::empty(404);
    };
    let (z, x, y) = match crate::mbtiles::MbTiles::parse_tile_target(ctx.path()) {
        Ok(coords) => coords,
        Err(_) => return Response::empty(400),
    };
    match mbtiles.get_tile(z, x, y) {
        Ok(tile) => {
            let mut headers = vec![(
                "Cache-Control",
                crate::mbtiles::TILE_CACHE_CONTROL.to_owned(),
            )];
            if tile.gzip {
                headers.push(("Content-Encoding", "gzip".to_owned()));
            }
            Response {
                status: 200,
                content_type: tile.content_type,
                body: tile.data,
                headers,
            }
        }
        Err(crate::mbtiles::TileError::InvalidCoordinates) => Response::empty(400),
        Err(crate::mbtiles::TileError::NotFound) => Response::empty(404),
        Err(crate::mbtiles::TileError::Unavailable) => Response::empty(503),
    }
}

pub(super) fn handle_basemap_or_asset(map: &BrowserMap, ctx: &AuthenticatedCtx<'_>) -> Response {
    let target = ctx.path();
    if let Some(basemap) = &map.assets.basemap
        && target.starts_with("/map/basemap/")
    {
        // Canonicalize so a linked directory cannot lead outside the basemap.
        return match basemap
            .tile(target)
            .and_then(|path| path.canonicalize().ok())
            .filter(|path| path.starts_with(&basemap.directory))
            .map(|path| load_file(&path, MAX_TILE_BYTES))
        {
            Some(Ok(body)) => Response {
                status: 200,
                content_type: basemap.content_type,
                body,
                headers: vec![],
            },
            _ => Response::empty(404),
        };
    }
    let asset = if matches!(target, "/map" | "/map/") {
        "/map/"
    } else {
        target
    };
    match map.assets.assets.get(asset) {
        Some((content_type, body)) => Response {
            status: 200,
            content_type,
            body: body.clone(),
            headers: vec![],
        },
        None => Response::empty(404),
    }
}

fn load_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(io::Error::other("invalid browser map asset"));
    }
    fs::read(path)
}

fn tile_origin(url: &str) -> io::Result<String> {
    let invalid =
        || io::Error::other("--map-tiles requires an HTTPS tile URL with {z}, {x}, and {y}");
    let (authority, path) = url
        .strip_prefix("https://")
        .and_then(|url| url.split_once('/'))
        .ok_or_else(invalid)?;
    let authority: http::uri::Authority = authority.parse().map_err(|_| invalid())?;
    if authority.host().is_empty()
        || !authority
            .as_str()
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
        || !["{z}", "{x}", "{y}"]
            .iter()
            .all(|placeholder| path.contains(placeholder))
        || path
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b"#\\".contains(&b))
    {
        return Err(invalid());
    }
    Ok(format!("https://{authority}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn basemap(metadata: &str) -> (tempfile::TempDir, io::Result<Basemap>) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("metadata.json"), metadata).unwrap();
        let basemap = Basemap::open(dir.path());
        (dir, basemap)
    }

    const VALID: &str = r#"{"name":"Exercise area","attribution":"USGS The National Map",
        "format":"png","minzoom":10,"maxzoom":15,"bounds":[-110.02,34.98,-109.97,35.02]}"#;

    #[test]
    fn basemap_resolves_only_in_range_tiles() {
        let (dir, basemap) = basemap(VALID);
        let basemap = basemap.unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert_eq!(
            basemap.tile("/map/basemap/12/789/1606.png"),
            Some(root.join("12/789/1606.png"))
        );
        for target in [
            "/map/basemap/9/1/1.png",
            "/map/basemap/16/1/1.png",
            "/map/basemap/10/1024/1.png",
            "/map/basemap/12/789/1606.jpg",
            "/map/basemap/12/../1606.png",
            "/map/basemap/12/789/1606/1.png",
            "/map/basemap/12/+789/1606.png",
            "/map/basemap//789/1606.png",
            "/map/basemap/metadata.json",
        ] {
            assert_eq!(basemap.tile(target), None, "{target}");
        }
        assert_eq!(
            basemap.client["tiles"], "/map/basemap/{z}/{x}/{y}.png",
            "client tile URL stays on the map origin"
        );
    }

    #[test]
    fn basemap_rejects_invalid_metadata() {
        for metadata in [
            "not json",
            &VALID.replace(r#""format":"png""#, r#""format":"svg""#),
            &VALID.replace(r#""minzoom":10"#, r#""minzoom":16"#),
            &VALID.replace(r#""maxzoom":15"#, r#""maxzoom":21"#),
            &VALID.replace("-109.97", "-110.5"),
            &VALID.replace(r#""name":"Exercise area""#, r#""name":" ""#),
        ] {
            assert!(basemap(metadata).1.is_err(), "{metadata}");
        }
    }
}
