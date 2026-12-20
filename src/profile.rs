//! Operator-assigned opaque profile archives. HTTP transport owns TLS verification;
//! this module authorizes the verified leaf against the current device store.
use crate::device;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

pub const MAX_PROFILE_BYTES: usize = 4 * 1024 * 1024;

fn error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

#[derive(Clone)]
pub struct Store {
    path: PathBuf,
}

pub(crate) struct AssignmentSummary {
    pub identity: String,
    pub name: String,
    pub sha256: String,
    pub size_bytes: i64,
    pub file_count: usize,
    pub files: Vec<String>,
}

impl Store {
    /// Use a dedicated database, separate from the device authorization store.
    pub fn init(path: &Path) -> io::Result<Self> {
        let mut db = Connection::open(path).map_err(error)?;
        let tx = db.transaction().map_err(error)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS profile_schema(version INTEGER PRIMARY KEY CHECK(version=1)); INSERT OR IGNORE INTO profile_schema VALUES(1); CREATE TABLE IF NOT EXISTS profile_assignments(identity TEXT PRIMARY KEY, name TEXT NOT NULL, archive BLOB NOT NULL);").map_err(error)?;
        tx.commit().map_err(error)?;
        Self::open(path)
    }
    pub fn open(path: &Path) -> io::Result<Self> {
        let store = Self {
            path: path.to_owned(),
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
        db.busy_timeout(Duration::from_millis(100)).map_err(error)?;
        let version: i64 = db
            .query_row("SELECT version FROM profile_schema", [], |r| r.get(0))
            .map_err(error)?;
        if version != 1 {
            return Err(error("unsupported profile store version"));
        }
        db.prepare("SELECT identity, name, archive FROM profile_assignments")
            .map_err(error)?;
        Ok(db)
    }
    /// Atomically replace one enabled device's assignment. Names are operator
    /// labels, never filesystem paths or client lookup keys. Archives are opaque:
    /// the operator supplies a TAK-compatible ZIP; the server never extracts it.
    pub fn assign(
        &self,
        devices: &device::Store,
        identity: &str,
        name: &str,
        archive: &[u8],
    ) -> io::Result<()> {
        devices.authorize(identity)?;
        if name.is_empty()
            || name.len() > 255
            || name.chars().any(char::is_control)
            || archive.is_empty()
            || archive.len() > MAX_PROFILE_BYTES
        {
            return Err(error("invalid profile name or size"));
        }
        self.connect(true)?.execute("INSERT INTO profile_assignments VALUES(?1, ?2, ?3) ON CONFLICT(identity) DO UPDATE SET name=excluded.name, archive=excluded.archive", params![identity, name, archive]).map_err(error)?;
        crate::audit::record("profile_assignment", "replaced", Some(identity), None);
        Ok(())
    }
    pub fn remove(&self, identity: &str) -> io::Result<()> {
        self.connect(true)?
            .execute(
                "DELETE FROM profile_assignments WHERE identity=?1",
                [identity],
            )
            .map_err(error)?;
        crate::audit::record("profile_assignment", "removed", Some(identity), None);
        Ok(())
    }
    pub(crate) fn count(&self) -> io::Result<i64> {
        self.connect(false)?
            .query_row("SELECT COUNT(*) FROM profile_assignments", [], |r| r.get(0))
            .map_err(error)
    }
    /// List assigned profiles without extracting or decompressing archive contents.
    /// Reads only central-directory member names if the opaque blob is a valid ZIP.
    pub(crate) fn list(&self) -> io::Result<Vec<AssignmentSummary>> {
        let db = self.connect(false)?;
        let mut stmt = db
            .prepare(
                "SELECT identity, name, length(archive),
                        CASE WHEN length(archive) <= ?1 THEN archive ELSE NULL END
                 FROM profile_assignments
                 ORDER BY name, identity
                 LIMIT 500",
            )
            .map_err(error)?;
        let rows = stmt
            .query_map([MAX_PROFILE_BYTES as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<Vec<u8>>>(3)?,
                ))
            })
            .map_err(error)?;
        let mut out = Vec::new();
        for row in rows {
            let (identity, name, size_bytes, archive) = row.map_err(error)?;
            let (sha256, file_count, files) = match archive {
                Some(bytes) => {
                    let digest = device::identity(&bytes);
                    let (count, names) = match zip::ZipArchive::new(std::io::Cursor::new(&bytes)) {
                        Ok(zip) => {
                            match zip.file_names().try_fold(Vec::new(), |mut names, entry| {
                                let entry = entry?;
                                if names.len() < 64
                                    && !entry.is_empty()
                                    && entry.len() <= 255
                                    && !entry.chars().any(char::is_control)
                                {
                                    names.push(entry.into_owned());
                                }
                                Ok::<_, zip::result::ZipError>(names)
                            }) {
                                Ok(names) => (zip.len(), names),
                                Err(_) => (0, Vec::new()),
                            }
                        }
                        Err(_) => (0, Vec::new()),
                    };
                    (digest, count, names)
                }
                None => (String::new(), 0, Vec::new()),
            };
            out.push(AssignmentSummary {
                identity,
                name,
                sha256,
                size_bytes,
                file_count,
                files,
            });
        }
        Ok(out)
    }
    /// Mount on the shared HTTPS router. `verified_leaf` MUST come from the
    /// successfully verified TLS connection, never a header, UID or query value.
    /// Query parameters (including syncSecago and guessed names) cannot select
    /// another assignment. Each successful GET returns the current full archive.
    pub fn handle(
        &self,
        devices: &device::Store,
        verified_leaf: Option<&[u8]>,
        method: &str,
        target: &str,
    ) -> Response {
        let path = target.split('?').next().unwrap_or(target);
        if !matches!(
            path,
            "/Marti/api/device/profile/connection" | "/api/connection"
        ) {
            return Response::empty(404);
        }
        if method != "GET" {
            return Response::empty(405);
        }
        let Some(leaf) = verified_leaf else {
            return Response::empty(401);
        };
        let identity = device::identity(leaf);
        if let Err(e) = devices.admit(&identity) {
            return Response::empty(if e.kind() == io::ErrorKind::PermissionDenied {
                403
            } else {
                503
            });
        }
        let archive: io::Result<Option<Vec<u8>>> = (|| {
            self.connect(false)?.query_row("SELECT archive FROM profile_assignments WHERE identity=?1 AND length(archive)<=?2", params![identity, MAX_PROFILE_BYTES as i64], |r| r.get(0)).optional().map_err(error)
        })();
        match archive {
            Ok(Some(body)) => Response {
                status: 200,
                content_type: Some("application/zip"),
                sha256: Some(device::identity(&body)),
                body,
            },
            Ok(None) => Response::empty(204),
            Err(_) => Response::empty(503),
        }
    }
}

/// Adapter should emit Content-Length, Cache-Control: no-store, and a quoted
/// ETag containing sha256 for 200 responses. Empty responses have no digest.
#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub content_type: Option<&'static str>,
    pub sha256: Option<String>,
    pub body: Vec<u8>,
}
impl Response {
    fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: None,
            sha256: None,
            body: Vec::new(),
        }
    }
}

pub fn command(args: &[String]) -> io::Result<()> {
    let usage = "Usage: profile init --store PATH; profile assign --store PATH --devices PATH --id SHA256 --name NAME --file ZIP; profile remove --store PATH --id SHA256";
    if args.len() < 3 || args[1] != "--store" {
        return Err(error(usage));
    }
    let path = Path::new(&args[2]);
    match (args[0].as_str(), args.len()) {
        ("init", 3) => {
            Store::init(path)?;
        }
        ("remove", 5) if args[3] == "--id" => Store::open(path)?.remove(&args[4])?,
        ("assign", 11)
            if args[3] == "--devices"
                && args[5] == "--id"
                && args[7] == "--name"
                && args[9] == "--file" =>
        {
            use std::io::Read;
            let mut archive = Vec::new();
            std::fs::File::open(&args[10])?
                .take(MAX_PROFILE_BYTES as u64 + 1)
                .read_to_end(&mut archive)?;
            Store::open(path)?.assign(
                &device::Store::open(Path::new(&args[4]))?,
                &args[6],
                &args[8],
                &archive,
            )?;
        }
        _ => return Err(error(usage)),
    }
    Ok(())
}
