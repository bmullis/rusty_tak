//! Bounded, atomic package storage for the shared HTTPS router.
//!
//! The router supplies the TLS-verified leaf, a bounded request reader and a
//! configured public HTTPS origin. No caller header is an authentication source.
use crate::device;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

pub const MAX_PACKAGE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_REQUEST_BYTES: usize = MAX_PACKAGE_BYTES + 4096;

fn error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

#[derive(Clone)]
pub struct Store {
    path: PathBuf,
}

pub(crate) struct Summary {
    pub hash: String,
    pub channel: String,
    pub owner: String,
    pub filename: String,
    pub creator: Option<String>,
    pub submitted: String,
    pub keywords: Vec<String>,
    pub size_bytes: i64,
}

/// Content-Length is the complete HTTP entity length, including multipart
/// framing. Router must reject ambiguous framing and enforce a read deadline.
pub struct Request<'a> {
    pub method: &'a str,
    pub target: &'a str,
    pub content_type: &'a str,
    pub content_length: usize,
    pub body: &'a mut dyn Read,
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    pub filename: Option<String>,
}
impl Response {
    fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: "text/html; charset=utf-8",
            body: vec![],
            filename: None,
        }
    }
    fn json(value: serde_json::Value) -> Self {
        Self {
            status: 200,
            content_type: "application/json",
            body: value.to_string().into_bytes(),
            filename: None,
        }
    }
}

impl Store {
    /// Dispatch only the package routes; callers retain enrollment and other
    /// shared routes. The public origin comes from operator configuration.
    pub fn route(
        &self,
        devices: &device::Store,
        origin: &str,
        request: &crate::https::Request,
    ) -> Option<crate::https::Response> {
        let path = request.target.split('?').next().unwrap_or("");
        if !(matches!(
            path,
            "/Marti/sync/missionupload"
                | "/Marti/api/sync/search"
                | "/Marti/sync/search"
                | "/Marti/sync/content"
        ) || (path.starts_with("/Marti/api/sync/metadata/") && path.ends_with("/tool")))
        {
            return None;
        }
        let response = self.handle(
            devices,
            request.verified_client_leaf.as_deref(),
            origin,
            Request {
                method: &request.method,
                target: &request.target,
                content_type: request.header("content-type").unwrap_or(""),
                content_length: request.body.len(),
                body: &mut &request.body[..],
            },
        );
        Some(crate::https::Response {
            status: response.status,
            content_type: response.content_type,
            body: response.body,
            headers: response
                .filename
                .map(|name| vec![("Content-Disposition", format!("inline; filename={name}"))])
                .unwrap_or_default(),
        })
    }
    pub fn init(path: &Path) -> io::Result<Self> {
        let db = Connection::open(path).map_err(error)?;
        db.execute_batch("BEGIN IMMEDIATE; CREATE TABLE IF NOT EXISTS package_schema(version INTEGER PRIMARY KEY CHECK(version=1)); INSERT OR IGNORE INTO package_schema VALUES(1); CREATE TABLE IF NOT EXISTS packages(hash TEXT PRIMARY KEY, channel TEXT NOT NULL, owner TEXT NOT NULL, filename TEXT NOT NULL, creator TEXT, submitted TEXT NOT NULL DEFAULT(strftime('%Y-%m-%dT%H:%M:%fZ','now')), keywords TEXT NOT NULL DEFAULT '', archive BLOB NOT NULL); COMMIT;").map_err(error)?;
        Self::open(path)
    }
    pub fn open(path: &Path) -> io::Result<Self> {
        let path = path.canonicalize()?;
        let db = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(error)?;
        Self::validate(&db, "main")?;
        Ok(Self { path })
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    fn connect_readonly(&self) -> io::Result<Connection> {
        let db =
            Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(error)?;
        db.busy_timeout(std::time::Duration::from_millis(100))
            .map_err(error)?;
        Self::validate(&db, "main")?;
        Ok(db)
    }
    pub(crate) fn count(&self) -> io::Result<i64> {
        self.connect_readonly()?
            .query_row("SELECT COUNT(*) FROM packages", [], |r| r.get(0))
            .map_err(error)
    }
    pub(crate) fn list(&self) -> io::Result<Vec<Summary>> {
        let db = self.connect_readonly()?;
        let mut stmt = db
            .prepare(
                "SELECT hash, channel, owner, filename, creator, submitted, keywords, length(archive)
                 FROM packages
                 ORDER BY submitted DESC, hash ASC
                 LIMIT 500",
            )
            .map_err(error)?;
        let rows = stmt
            .query_map([], |r| {
                let keywords_raw: String = r.get(6)?;
                Ok(Summary {
                    hash: r.get(0)?,
                    channel: r.get(1)?,
                    owner: r.get(2)?,
                    filename: r.get(3)?,
                    creator: r.get(4)?,
                    submitted: r.get(5)?,
                    keywords: keywords_raw
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect(),
                    size_bytes: r.get(7)?,
                })
            })
            .map_err(error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(error)
    }
    fn validate(db: &Connection, schema: &str) -> io::Result<()> {
        let version: i64 = db
            .query_row(
                &format!("SELECT version FROM {schema}.package_schema"),
                [],
                |r| r.get(0),
            )
            .map_err(error)?;
        if version != 1 {
            return Err(error("unsupported package schema"));
        }
        db.prepare(&format!("SELECT hash,channel,owner,filename,creator,submitted,keywords,archive FROM {schema}.packages")).map_err(error)?;
        Ok(())
    }
    pub(crate) fn connect(&self, devices: &device::Store) -> io::Result<Connection> {
        let db = devices.connect(true)?;
        // mode=rw prevents silently recreating a removed package database.
        let uri = format!(
            "file:{}?mode=rw",
            self.path
                .to_string_lossy()
                .bytes()
                .map(|b| format!("%{b:02X}"))
                .collect::<String>()
        );
        db.execute("ATTACH DATABASE ?1 AS package", [uri])
            .map_err(error)?;
        Self::validate(&db, "package")?;
        Ok(db)
    }
    /// Unknown and forbidden package IDs both return 404. An authenticated
    /// search with no matching receive grant returns an empty data array.
    pub fn handle(
        &self,
        devices: &device::Store,
        verified_leaf: Option<&[u8]>,
        origin: &str,
        request: Request<'_>,
    ) -> Response {
        match self.execute(devices, verified_leaf, origin, request) {
            Ok(response) => response,
            Err(_) => Response::empty(503),
        }
    }
    fn execute(
        &self,
        devices: &device::Store,
        leaf: Option<&[u8]>,
        origin: &str,
        request: Request<'_>,
    ) -> io::Result<Response> {
        let Some(leaf) = leaf else {
            return Ok(Response::empty(401));
        };
        let identity = device::identity(leaf);
        if let Err(e) = devices.admit(&identity) {
            return if e.kind() == io::ErrorKind::PermissionDenied {
                Ok(Response::empty(403))
            } else {
                Err(e)
            };
        }
        let (path, query) = request
            .target
            .split_once('?')
            .unwrap_or((request.target, ""));
        let Some(query) = parse_query(query) else {
            return Ok(Response::empty(400));
        };
        let arg = |name: &str| {
            query
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
        };
        let mut db = self.connect(devices)?;
        if path == "/Marti/sync/missionupload" {
            if request.method != "POST" {
                return Ok(Response::empty(405));
            }
            let Some(channel) = arg("channel") else {
                return Ok(Response::empty(400));
            };
            if !grant(&db, &identity, channel, true)? {
                return Ok(Response::empty(403));
            }
            if request.content_length > MAX_REQUEST_BYTES {
                return Ok(Response::empty(413));
            }
            let mut body = vec![0; request.content_length];
            if request.body.read_exact(&mut body).is_err() {
                return Ok(Response::empty(400));
            }
            let Some((filename, archive)) = multipart(request.content_type, &body) else {
                return Ok(Response::empty(400));
            };
            if archive.len() > MAX_PACKAGE_BYTES {
                return Ok(Response::empty(413));
            }
            let hash = device::identity(archive);
            if arg("hash").is_some_and(|v| v != hash) {
                return Ok(Response::empty(400));
            }
            if arg("creatorUid").is_some_and(|v| v.len() > 255 || v.chars().any(char::is_control)) {
                return Ok(Response::empty(400));
            }
            let tx = db.transaction().map_err(error)?;
            if !grant(&tx, &identity, channel, true)? {
                return Ok(Response::empty(403));
            }
            // A global content ID cannot be reassigned to a different channel
            // or owner, even when the submitted bytes are identical.
            let exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM package.packages WHERE hash=?1)",
                    [&hash],
                    |r| r.get(0),
                )
                .map_err(error)?;
            if exists {
                return Ok(Response::empty(409));
            }
            tx.execute("INSERT INTO package.packages(hash,channel,owner,filename,creator,archive) VALUES(?1,?2,?3,?4,?5,?6)", params![hash,channel,identity,filename,arg("creatorUid"),archive]).map_err(error)?;
            tx.commit().map_err(error)?;
            return Ok(Response {
                status: 200,
                filename: None,
                content_type: "text/html; charset=utf-8",
                body: format!(
                    "{}/Marti/api/sync/metadata/{hash}/tool",
                    origin.trim_end_matches('/')
                )
                .into_bytes(),
            });
        }
        if matches!(path, "/Marti/api/sync/search" | "/Marti/sync/search") {
            if request.method != "GET" {
                return Ok(Response::empty(405));
            }
            let protection = mission_protection(&db)?;
            let mut statement = db.prepare(&format!("SELECT p.hash,p.filename,p.creator,p.submitted,p.owner,p.keywords,length(p.archive),p.rowid FROM package.packages p JOIN memberships m ON m.channel=p.channel JOIN devices d ON d.id=m.device JOIN channels c ON c.name=m.channel WHERE d.id=?1 AND d.enabled=1 AND m.receive=1 AND (?2 IS NULL OR p.hash=?2) AND {protection} ORDER BY p.hash LIMIT 100")).map_err(error)?;
            let rows = statement.query_map(params![identity,arg("hash")], |r| {
                let hash: String = r.get(0)?; let filename: String = r.get(1)?; let keywords: String = r.get(5)?;
                // The native ATAK route uses a different envelope and field casing
                // from the API route, but shares its authorization query.
                if path == "/Marti/sync/search" {
                    let submitted: String = r.get(3)?;
                    let seconds = submitted.split('.').next().unwrap_or(&submitted).trim_end_matches('Z');
                    return Ok(json!({"UID":hash,"Name":filename,"Hash":hash,
                        "CreatorUid":r.get::<_,Option<String>>(2)?,
                        "SubmissionDateTime":format!("{seconds}.000Z"),"EXPIRATION":"-1",
                        "Keywords":["missionpackage"],"MIMEType":"application/zip",
                        "Size":r.get::<_,i64>(6)?.to_string(),
                        "SubmissionUser":r.get::<_,String>(4)?,
                        "PrimaryKey":r.get::<_,i64>(7)?.to_string(),"Tool":"public"}));
                }
                Ok(json!({"filename":filename,"name":filename,"hash":hash,"uid":hash,"creatorUid":r.get::<_,Option<String>>(2)?,"submissionTime":r.get::<_,String>(3)?,"submitter":r.get::<_,String>(4)?,"keywords":keywords.split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>(),"mimeType":"application/zip","size":r.get::<_,i64>(6)?,"tool":null,"groups":[],"expiration":null,"latitude":0,"longitude":0,"altitude":0}))
            }).map_err(error)?.collect::<Result<Vec<_>,_>>().map_err(error)?;
            if path == "/Marti/sync/search" {
                return Ok(Response::json(
                    json!({"resultCount":rows.len(),"results":rows}),
                ));
            }
            return Ok(Response::json(
                json!({"version":"3","type":"gov.tak.api.comms.takserver.mission.data.Resource","data":rows,"messages":[],"nodeId":"rusty-tak"}),
            ));
        }
        let metadata_hash = path
            .strip_prefix("/Marti/api/sync/metadata/")
            .and_then(|s| s.strip_suffix("/tool"));
        let hash = if path == "/Marti/sync/content" {
            arg("hash")
        } else {
            metadata_hash
        };
        let Some(hash) = hash else {
            return Ok(Response::empty(404));
        };
        if hash.len() != 64
            || !hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Ok(Response::empty(404));
        }
        if metadata_hash.is_some() && request.method == "PUT" {
            if request.content_length > 1024 {
                return Ok(Response::empty(413));
            }
            let mut body = vec![0; request.content_length];
            if request.body.read_exact(&mut body).is_err() {
                return Ok(Response::empty(400));
            }
            let Ok(keywords) = std::str::from_utf8(&body) else {
                return Ok(Response::empty(400));
            };
            if !keywords
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" ,._-".contains(&b))
            {
                return Ok(Response::empty(400));
            }
            let changed=db.execute("UPDATE package.packages SET keywords=?1 WHERE hash=?2 AND owner=?3 AND EXISTS(SELECT 1 FROM memberships m JOIN devices d ON d.id=m.device JOIN channels c ON c.name=m.channel WHERE m.channel=packages.channel AND d.id=?3 AND d.enabled=1 AND m.send=1)", params![keywords,hash,identity]).map_err(error)?;
            return Ok(Response::empty(if changed == 1 { 200 } else { 404 }));
        }
        if !matches!(request.method, "GET" | "HEAD") {
            return Ok(Response::empty(405));
        }
        // One SQL statement checks current rights and reads the committed blob.
        let protection = mission_protection(&db)?;
        let body: Option<(Vec<u8>, String)>=db.query_row(&format!("SELECT CASE WHEN ?3 THEN X'' ELSE p.archive END,p.filename FROM package.packages p JOIN memberships m ON m.channel=p.channel JOIN devices d ON d.id=m.device JOIN channels c ON c.name=m.channel WHERE p.hash=?1 AND d.id=?2 AND d.enabled=1 AND m.receive=1 AND length(p.archive)<=?4 AND {protection}"), params![hash,identity,request.method=="HEAD",MAX_PACKAGE_BYTES as i64], |r| Ok((r.get(0)?,r.get(1)?))).optional().map_err(error)?;
        Ok(match body {
            Some((body, filename)) => Response {
                status: 200,
                filename: (request.method != "HEAD").then_some(filename),
                content_type: if request.method == "HEAD" {
                    "text/html; charset=utf-8"
                } else {
                    "application/zip"
                },
                body,
            },
            None => Response::empty(404),
        })
    }
}

// Once mission-bound, a package remains protected even after removal from the
// current snapshot: historical change records still reference its digest.
fn mission_protection(db: &Connection) -> io::Result<&'static str> {
    let initialized: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name IN ('mission_items','mission_changes','mission_sync_schema'))", [], |r|r.get(0)).map_err(error)?;
    Ok(if initialized {
        "(NOT EXISTS(SELECT 1 FROM mission_items i WHERE i.kind='hash' AND i.key=p.hash) OR EXISTS(SELECT 1 FROM mission_items i JOIN mission_subscriptions s ON s.mission=i.mission JOIN missions ms ON ms.name=i.mission WHERE i.kind='hash' AND i.key=p.hash AND s.identity=d.id AND ms.channel=p.channel))"
    } else {
        "1"
    })
}

fn grant(db: &Connection, id: &str, channel: &str, send: bool) -> io::Result<bool> {
    db.query_row("SELECT EXISTS(SELECT 1 FROM memberships m JOIN devices d ON d.id=m.device JOIN channels c ON c.name=m.channel WHERE d.id=?1 AND d.enabled=1 AND c.name=?2 AND ((?3 AND m.send=1) OR (NOT ?3 AND m.receive=1)))", params![id,channel,send], |r| r.get(0)).map_err(error)
}

fn parse_query(query: &str) -> Option<Vec<(String, String)>> {
    fn decode(s: &str) -> Option<String> {
        let mut out = Vec::new();
        let mut bytes = s.bytes();
        while let Some(b) = bytes.next() {
            out.push(match b {
                b'%' => u8::from_str_radix(
                    std::str::from_utf8(&[bytes.next()?, bytes.next()?]).ok()?,
                    16,
                )
                .ok()?,
                b'+' => b' ',
                b => b,
            });
        }
        String::from_utf8(out).ok()
    }
    let mut pairs = Vec::new();
    for pair in query.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = pair.split_once('=')?;
        let k = decode(k)?;
        if pairs.iter().any(|(key, _)| key == &k) {
            return None;
        }
        pairs.push((k, decode(v)?));
    }
    Some(pairs)
}

/// Deliberately accepts exactly one ZIP part. ZIP bytes are opaque and never
/// extracted. Unsupported multipart shapes fail closed instead of partial save.
fn multipart<'a>(content_type: &str, body: &'a [u8]) -> Option<(String, &'a [u8])> {
    let boundary = content_type
        .strip_prefix("multipart/form-data; boundary=")?
        .trim_matches('"');
    if boundary.is_empty()
        || boundary.len() > 70
        || !boundary
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return None;
    }
    let body = body.strip_prefix(format!("--{boundary}\r\n").as_bytes())?;
    let end = body.windows(4).position(|s| s == b"\r\n\r\n")?;
    if end > 2048 {
        return None;
    }
    let headers = std::str::from_utf8(&body[..end]).ok()?;
    let mut lines = headers.split("\r\n");
    let disposition = lines.next()?;
    let disposition = disposition.strip_prefix("Content-Disposition: form-data; name=\"")?;
    let (_, name) = disposition.split_once("\"; filename=\"")?;
    let name = name.strip_suffix('"')?;
    if name.is_empty()
        || name.len() > 255
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || name.starts_with('.')
    {
        return None;
    }
    if lines.next()? != "Content-Type: application/zip" || lines.next().is_some() {
        return None;
    }
    let filename = if name.ends_with(".zip") {
        name.to_string()
    } else if !name.contains('.') {
        format!("{name}.zip")
    } else {
        return None;
    };
    let archive = body[end + 4..].strip_suffix(format!("\r\n--{boundary}--\r\n").as_bytes())?;
    let delimiter = format!("\r\n--{boundary}");
    if archive.is_empty()
        || archive
            .windows(boundary.len() + 4)
            .any(|w| w == delimiter.as_bytes())
    {
        return None;
    }
    Some((filename, archive))
}
