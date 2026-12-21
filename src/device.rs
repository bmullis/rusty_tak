//! Durable certificate authorization, independent of CoT routing identity.
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    fs::File,
    io::{self, BufReader},
    net::{Shutdown, TcpStream},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

fn error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

/// Stable operator identifier for the exact leaf certificate DER.
pub fn identity(der: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, der)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(crate) fn valid_local_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub(crate) fn certificate_not_after(der: &[u8]) -> Option<i64> {
    x509_parser::parse_x509_certificate(der)
        .ok()
        .map(|(_, cert)| cert.validity().not_after.timestamp())
}

fn certificate(path: &Path) -> io::Result<(String, Option<i64>)> {
    let certs = rustls_pemfile::certs(&mut BufReader::new(File::open(path)?))
        .collect::<Result<Vec<_>, _>>()?;
    if certs.len() != 1 {
        return Err(error("provide exactly one leaf PEM certificate"));
    }
    let der = certs[0].as_ref();
    Ok((identity(der), certificate_not_after(der)))
}

#[derive(Clone)]
pub struct Store {
    path: PathBuf,
    directory_config: Option<PathBuf>,
}
impl Store {
    /// Explicit initialization only; server startup never creates an empty store.
    pub fn init(path: &Path) -> io::Result<Self> {
        let mut db = Connection::open(path).map_err(error)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(error)?;
        let _: String = db
            .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
            .map_err(error)?;
        let tx = db.transaction().map_err(error)?;
        let version: i64 = tx
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(error)?;
        if version == 0 {
            tx.execute_batch("CREATE TABLE devices (id TEXT PRIMARY KEY, enabled INTEGER NOT NULL CHECK(enabled IN (0,1))); PRAGMA user_version = 1;").map_err(error)?;
        } else if !(1..=3).contains(&version) {
            return Err(error("unsupported device store version"));
        }
        if version < 2 {
            tx.execute_batch(
                "CREATE TABLE channels (name TEXT PRIMARY KEY);
                CREATE TABLE memberships (channel TEXT NOT NULL REFERENCES channels(name),
                    device TEXT NOT NULL REFERENCES devices(id),
                    send INTEGER NOT NULL CHECK(send IN (0,1)),
                    receive INTEGER NOT NULL CHECK(receive IN (0,1)),
                    PRIMARY KEY(channel, device)); PRAGMA user_version = 2;",
            )
            .map_err(error)?;
        }
        if version < 3 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS admin_roles (device TEXT PRIMARY KEY REFERENCES devices(id));
                PRAGMA user_version = 3;",
            )
            .map_err(error)?;
        }
        tx.commit().map_err(error)?;
        crate::audit::record("device_store", "initialized", None, None);
        Self::open(path)
    }
    pub fn open(path: &Path) -> io::Result<Self> {
        let store = Self {
            path: path.to_path_buf(),
            directory_config: None,
        };
        let db = store.connect(false)?;
        let mode: String = db
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .map_err(error)?;
        drop(db);
        if !mode.eq_ignore_ascii_case("wal")
            && let Ok(writer) = store.connect(true)
        {
            let _ = writer.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0));
        }
        Ok(store)
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn connect(&self, write: bool) -> io::Result<Connection> {
        // WAL readers map the shared-memory index; open read-write without
        // CREATE so missing stores still fail closed, and enforce read-only
        // SQL with PRAGMA query_only.
        let db = match Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE) {
            Ok(db) => db,
            Err(err) if !write => {
                Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .map_err(|_| error(err))?
            }
            Err(err) => return Err(error(err)),
        };
        db.busy_timeout(if write {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(2)
        })
        .map_err(error)?;
        if !write {
            db.execute_batch("PRAGMA query_only = ON;").map_err(error)?;
        }
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(error)?;
        if version != 2 && version != 3 {
            return Err(error(
                "unsupported device store version; run device init to initialize or migrate the store",
            ));
        }
        if write {
            db.execute_batch("PRAGMA foreign_keys = ON;")
                .map_err(error)?;
        }
        db.prepare("SELECT channel, device, send, receive FROM memberships")
            .map_err(error)?;
        db.prepare("SELECT name FROM channels").map_err(error)?;
        db.prepare("SELECT id, enabled FROM devices")
            .map_err(error)?;
        if version == 3 {
            db.prepare("SELECT device FROM admin_roles")
                .map_err(error)?;
        }
        Ok(db)
    }
    pub fn create(&self, cert: &Path) -> io::Result<String> {
        let (id, not_after) = certificate(cert)?;
        // A repeated create must never silently re-enable a disabled identity.
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(error)?;
        let changed = tx
            .execute(
                "INSERT INTO devices(id, enabled) VALUES (?1, 1) ON CONFLICT(id) DO NOTHING",
                [&id],
            )
            .map_err(error)?;
        if let Some(ts) = not_after {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS device_certificates (device TEXT PRIMARY KEY REFERENCES devices(id), not_after INTEGER NOT NULL);",
            )
            .map_err(error)?;
            tx.execute(
                "INSERT INTO device_certificates(device, not_after) VALUES (?1, ?2) ON CONFLICT(device) DO UPDATE SET not_after = excluded.not_after",
                params![&id, ts],
            )
            .map_err(error)?;
        }
        tx.commit().map_err(error)?;
        crate::audit::record(
            "device_create",
            if changed == 0 { "unchanged" } else { "enabled" },
            Some(&id),
            None,
        );
        Ok(id)
    }
    pub fn disable(&self, id: &str) -> io::Result<()> {
        self.set_enabled_guarded(id, false, None)
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> io::Result<()> {
        self.set_enabled_guarded(id, enabled, None)
    }

    /// Enable or disable a device atomically. When `actor_guard` is provided and
    /// `enabled` is `false`, refuses (`PermissionDenied`) if `id` is the actor or
    /// shares an enrollment scope whose cascade would disable the actor.
    pub fn set_enabled_guarded(
        &self,
        id: &str,
        enabled: bool,
        actor_guard: Option<&str>,
    ) -> io::Result<()> {
        if !valid_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid device identity",
            ));
        }
        if !enabled && actor_guard == Some(id) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "You cannot disable your own admin certificate.",
            ));
        }
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(error)?;
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM devices WHERE id = ?1)",
                [id],
                |r| r.get(0),
            )
            .map_err(error)?;
        if !exists {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "unknown device identity",
            ));
        }
        if !enabled {
            let enrollment: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='enrollment_scopes')",
                    [],
                    |r| r.get(0),
                )
                .map_err(error)?;
            if enrollment {
                if let Some(actor) = actor_guard {
                    let cascades_to_actor: bool = tx
                        .query_row(
                            "SELECT EXISTS(
                                SELECT 1 FROM enrolled_certificates target
                                JOIN enrolled_certificates caller ON caller.scope = target.scope
                                WHERE target.id = ?1 AND caller.id = ?2
                            )",
                            params![id, actor],
                            |r| r.get(0),
                        )
                        .map_err(error)?;
                    if cascades_to_actor {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "You cannot disable a sibling certificate sharing the enrollment scope of your own admin certificate.",
                        ));
                    }
                }
                tx.execute(
                    "UPDATE enrollment_scopes SET enabled=0 WHERE name IN (SELECT scope FROM enrolled_certificates WHERE id=?1)",
                    [id],
                )
                .map_err(error)?;
                tx.execute(
                    "UPDATE devices SET enabled=0 WHERE id IN (SELECT id FROM enrolled_certificates WHERE scope IN (SELECT scope FROM enrolled_certificates WHERE id=?1))",
                    [id],
                )
                .map_err(error)?;
            }
        }
        tx.execute(
            "UPDATE devices SET enabled = ?2 WHERE id = ?1",
            params![id, enabled],
        )
        .map_err(error)?;
        tx.commit().map_err(error)?;
        crate::audit::record(
            if enabled {
                "device_enable"
            } else {
                "device_disable"
            },
            if enabled { "enabled" } else { "disabled" },
            Some(id),
            None,
        );
        Ok(())
    }

    /// Atomically enable or disable a batch of devices (`1..=200`) in one SQLite
    /// `Immediate` transaction. If `enabled` is `false` and `actor_guard` is set,
    /// refuses (`PermissionDenied`) and rolls back the entire batch whenever any
    /// targeted device matches the actor or triggers an enrollment-sibling cascade
    /// affecting the actor.
    pub fn bulk_set_enabled_guarded(
        &self,
        ids: &[String],
        enabled: bool,
        actor_guard: Option<&str>,
    ) -> io::Result<Vec<String>> {
        if ids.is_empty() || ids.len() > 200 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "provide between 1 and 200 device identities",
            ));
        }
        let mut unique = Vec::with_capacity(ids.len());
        let mut seen = std::collections::HashSet::with_capacity(ids.len());
        for id in ids {
            if !valid_id(id) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid device identity",
                ));
            }
            if seen.insert(id.as_str()) {
                unique.push(id.clone());
            }
        }
        if !enabled
            && let Some(actor) = actor_guard
            && unique.iter().any(|id| id == actor)
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "You cannot disable your own admin certificate.",
            ));
        }
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(error)?;
        let enrollment: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='enrollment_scopes')",
                [],
                |r| r.get(0),
            )
            .map_err(error)?;
        if !enabled
            && enrollment
            && let Some(actor) = actor_guard
        {
            for id in &unique {
                let cascades_to_actor: bool = tx
                    .query_row(
                        "SELECT EXISTS(
                            SELECT 1 FROM enrolled_certificates target
                            JOIN enrolled_certificates caller ON caller.scope = target.scope
                            WHERE target.id = ?1 AND caller.id = ?2
                        )",
                        params![id, actor],
                        |r| r.get(0),
                    )
                    .map_err(error)?;
                if cascades_to_actor {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "You cannot disable a sibling certificate sharing the enrollment scope of your own admin certificate.",
                    ));
                }
            }
        }
        for id in &unique {
            let exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM devices WHERE id = ?1)",
                    [id],
                    |r| r.get(0),
                )
                .map_err(error)?;
            if !exists {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "unknown device identity",
                ));
            }
        }
        for id in &unique {
            if !enabled && enrollment {
                tx.execute(
                    "UPDATE enrollment_scopes SET enabled=0 WHERE name IN (SELECT scope FROM enrolled_certificates WHERE id=?1)",
                    [id],
                )
                .map_err(error)?;
                tx.execute(
                    "UPDATE devices SET enabled=0 WHERE id IN (SELECT id FROM enrolled_certificates WHERE scope IN (SELECT scope FROM enrolled_certificates WHERE id=?1))",
                    [id],
                )
                .map_err(error)?;
            }
            tx.execute(
                "UPDATE devices SET enabled = ?2 WHERE id = ?1",
                params![id, enabled],
            )
            .map_err(error)?;
        }
        tx.commit().map_err(error)?;
        Ok(unique)
    }

    /// Fail-closed check: requires registered, enabled, directory-admitted, AND admin role.
    /// Missing or corrupt stores return Err so callers fail closed with 503.
    pub fn is_admin(&self, id: &str) -> io::Result<bool> {
        let db = self.connect(false)?;
        match self.authorize_on(&db, id) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(false),
            other => other?,
        }
        let has_roles: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='admin_roles')",
                [],
                |r| r.get(0),
            )
            .map_err(error)?;
        if !has_roles {
            return Ok(false);
        }
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM admin_roles a JOIN devices d ON d.id = a.device WHERE a.device = ?1 AND d.enabled = 1)",
            [id],
            |r| r.get(0),
        )
        .map_err(error)
    }

    /// Operator CLI-only admin role management. Enrollment never calls this.
    pub fn set_admin(&self, id: &str, enabled: bool) -> io::Result<()> {
        if !valid_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid device identity",
            ));
        }
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(error)?;
        let version: i64 = tx
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(error)?;
        if version < 3 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS admin_roles (device TEXT PRIMARY KEY REFERENCES devices(id));
                PRAGMA user_version = 3;",
            )
            .map_err(error)?;
        }
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM devices WHERE id = ?1)",
                [id],
                |r| r.get(0),
            )
            .map_err(error)?;
        if !exists {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "unknown device identity",
            ));
        }
        if enabled {
            tx.execute(
                "INSERT INTO admin_roles(device) VALUES (?1) ON CONFLICT(device) DO NOTHING",
                [id],
            )
            .map_err(error)?;
        } else {
            tx.execute("DELETE FROM admin_roles WHERE device = ?1", [id])
                .map_err(error)?;
        }
        tx.commit().map_err(error)?;
        crate::audit::record(
            "device_admin",
            if enabled { "granted" } else { "revoked" },
            Some(id),
            None,
        );
        Ok(())
    }

    /// Atomically register a new local user + leaf certificate.
    /// Existing identities and duplicate names are rejected without re-enabling.
    /// Never grants admin privileges.
    pub fn register_local_user(&self, name: &str, cert_pem: &str) -> io::Result<String> {
        if !valid_local_name(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "name must be 1-64 ASCII letters, digits, dots, underscores or hyphens",
            ));
        }
        let certs = rustls_pemfile::certs(&mut io::Cursor::new(cert_pem))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "provide one valid PEM certificate",
                )
            })?;
        if certs.len() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "provide exactly one leaf PEM certificate",
            ));
        }
        let (_, parsed) = x509_parser::parse_x509_certificate(certs[0].as_ref()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "provide one valid X.509 PEM certificate",
            )
        })?;
        let not_after = parsed.validity().not_after.timestamp();
        let id = identity(certs[0].as_ref());
        let mut db = self.connect(true)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(error)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS local_users (name TEXT PRIMARY KEY, device TEXT NOT NULL UNIQUE REFERENCES devices(id));
             CREATE TABLE IF NOT EXISTS device_certificates (device TEXT PRIMARY KEY REFERENCES devices(id), not_after INTEGER NOT NULL);",
        )
        .map_err(error)?;
        let device_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM devices WHERE id = ?1)",
                [&id],
                |r| r.get(0),
            )
            .map_err(error)?;
        if device_exists {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "a device with this certificate is already registered",
            ));
        }
        let name_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM local_users WHERE name = ?1)",
                [name],
                |r| r.get(0),
            )
            .map_err(error)?;
        if name_exists {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "a local user with this name already exists",
            ));
        }
        tx.execute("INSERT INTO devices(id, enabled) VALUES (?1, 1)", [&id])
            .map_err(error)?;
        tx.execute(
            "INSERT INTO local_users(name, device) VALUES (?1, ?2)",
            params![name, id],
        )
        .map_err(error)?;
        tx.execute(
            "INSERT INTO device_certificates(device, not_after) VALUES (?1, ?2) ON CONFLICT(device) DO UPDATE SET not_after = excluded.not_after",
            params![&id, not_after],
        )
        .map_err(error)?;
        tx.commit().map_err(error)?;
        Ok(id)
    }

    pub(crate) fn count(&self) -> io::Result<i64> {
        let db = self.connect(false)?;
        db.query_row("SELECT COUNT(*) FROM devices", [], |r| r.get(0))
            .map_err(error)
    }

    pub fn list(&self) -> io::Result<Vec<(String, bool)>> {
        let db = self.connect(false)?;
        let mut query = db
            .prepare("SELECT id, enabled FROM devices ORDER BY id")
            .map_err(error)?;
        query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(error)
    }

    /// Return the local user display name for `id` when registered via local users, if any.
    pub fn local_user_name(&self, id: &str) -> io::Result<Option<String>> {
        let db = self.connect(false)?;
        let has_local_users: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='local_users')",
                [],
                |r| r.get(0),
            )
            .map_err(error)?;
        if !has_local_users {
            return Ok(None);
        }
        db.query_row(
            "SELECT name FROM local_users WHERE device = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(error)
    }

    pub fn list_with_roles(&self) -> io::Result<Vec<(String, bool, bool)>> {
        let db = self.connect(false)?;
        let has_roles: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='admin_roles')",
                [],
                |r| r.get(0),
            )
            .map_err(error)?;
        if !has_roles {
            return self.list().map(|rows| {
                rows.into_iter()
                    .map(|(id, enabled)| (id, enabled, false))
                    .collect()
            });
        }
        let mut query = db
            .prepare(
                "SELECT d.id, d.enabled, a.device IS NOT NULL FROM devices d LEFT JOIN admin_roles a ON a.device = d.id ORDER BY d.id",
            )
            .map_err(error)?;
        query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(error)
    }
    pub fn authorize(&self, id: &str) -> io::Result<()> {
        let db = self.connect(false)?;
        self.authorize_on(&db, id)
    }
    pub(crate) fn authorize_on(&self, db: &Connection, id: &str) -> io::Result<()> {
        let enabled: Option<bool> = db
            .query_row(
                "SELECT enabled FROM devices WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .map_err(error)?;
        if enabled == Some(true) {
            crate::directory::authorize_on(self, db, id)
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "device is absent or disabled",
            ))
        }
    }
    /// Select fresh directory checks at application admission, not per frame.
    pub fn with_fresh_directory(mut self, config: &Path) -> Self {
        self.directory_config = Some(config.to_path_buf());
        self
    }

    pub(crate) fn directory_config(&self) -> Option<&Path> {
        self.directory_config.as_deref()
    }

    pub fn admit(&self, id: &str) -> io::Result<()> {
        self.authorize(id)?;
        if let Some(config) = &self.directory_config {
            crate::directory::admit(self, id, config)?;
            self.authorize(id)?;
        }
        Ok(())
    }
    /// Check admission and watch idle/partial-frame sessions as well as active ones.
    pub fn watch(&self, der: &[u8], socket: &TcpStream) -> io::Result<Session> {
        const MAX_ADMIT_RETRIES: usize = 4;
        let id = identity(der);
        self.admit(&id)?;
        let refresh_interval = match &self.directory_config {
            Some(config) if crate::directory::has_lease(self, &id)? => {
                crate::directory::refresh_interval(config)?
            }
            _ => None,
        };
        let initial_deadline = match refresh_interval {
            Some(interval) => Some(
                Instant::now()
                    .checked_add(interval)
                    .ok_or_else(|| error("refresh deadline overflow"))?,
            ),
            None => None,
        };
        let socket = socket.try_clone()?;
        let store = self.clone();
        let (stop, stopped) = mpsc::channel();
        let handle = thread::spawn(move || {
            let mut next_refresh = initial_deadline;
            while matches!(
                stopped.recv_timeout(Duration::from_millis(100)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                if store.authorize(&id).is_err() {
                    crate::audit::record("access", "revoked_or_store_unavailable", Some(&id), None);
                    let _ = socket.shutdown(Shutdown::Both);
                    break;
                }
                if let (Some(interval), Some(deadline)) = (refresh_interval, next_refresh)
                    && Instant::now() >= deadline
                {
                    let mut admitted = store.admit(&id);
                    for _ in 0..MAX_ADMIT_RETRIES {
                        if admitted.is_ok() || store.authorize(&id).is_err() {
                            break;
                        }
                        admitted = store.admit(&id);
                    }
                    if admitted.is_err() {
                        crate::audit::record(
                            "access",
                            "directory_session_revoked",
                            Some(&id),
                            None,
                        );
                        let _ = socket.shutdown(Shutdown::Both);
                        break;
                    }
                    match Instant::now().checked_add(interval) {
                        Some(next) => next_refresh = Some(next),
                        None => {
                            crate::audit::record(
                                "access",
                                "directory_session_revoked",
                                Some(&id),
                                None,
                            );
                            let _ = socket.shutdown(Shutdown::Both);
                            break;
                        }
                    }
                }
            }
        });
        Ok(Session {
            stop,
            handle: Some(handle),
        })
    }
}

pub struct Session {
    stop: mpsc::Sender<()>,
    handle: Option<thread::JoinHandle<()>>,
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Local administrative command. Admin roles are managed only via this local CLI.
pub fn command(args: &[String]) -> io::Result<()> {
    let usage = "Usage: rusty-tak device init|list --store PATH; device create --store PATH --cert LEAF.pem [--admin]; device disable --store PATH --id SHA256; device set-admin --store PATH --id SHA256 --enabled true|false";
    if args.len() < 3 || args[1] != "--store" {
        return Err(error(usage));
    }
    let path = Path::new(&args[2]);
    match (args[0].as_str(), args.len()) {
        ("init", 3) => {
            Store::init(path)?;
        }
        ("list", 3) => {
            for (id, enabled, admin) in Store::open(path)?.list_with_roles()? {
                let state = if enabled { "enabled" } else { "disabled" };
                if admin {
                    println!("{id} {state} admin");
                } else {
                    println!("{id} {state}");
                }
            }
        }
        ("create", 5) if args[3] == "--cert" => {
            println!("{}", Store::open(path)?.create(Path::new(&args[4]))?);
        }
        ("create", 6) if args[3] == "--cert" && args[5] == "--admin" => {
            let store = Store::open(path)?;
            let id = store.create(Path::new(&args[4]))?;
            store.set_admin(&id, true)?;
            println!("{id}");
        }
        ("disable", 5) if args[3] == "--id" => {
            Store::open(path)?.disable(&args[4])?;
        }
        ("set-admin", 7) if args[3] == "--id" && args[5] == "--enabled" => {
            let enabled = match args[6].as_str() {
                "true" => true,
                "false" => false,
                _ => return Err(error(usage)),
            };
            Store::open(path)?.set_admin(&args[4], enabled)?;
        }
        _ => return Err(error(usage)),
    }
    Ok(())
}
