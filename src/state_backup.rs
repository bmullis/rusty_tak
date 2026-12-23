//! Offline whole-dataset SQLite backup and restore (`rusty-tak state backup|restore`).
//!
//! Snapshots all configured Rusty TAK SQLite stores atomically via SQLite's online
//! Backup API while all writers are stopped, verifies `PRAGMA integrity_check`
//! before and after transfer, records SHA-256 checksums and byte counts in
//! `manifest.json`, flushes files and directories with `sync_all()`, and publishes
//! completion atomically via an exclusive `COMPLETE` marker (`rusty-tak-state-v1\n`).
use ring::digest::{Context, SHA256};
use rusqlite::{Connection, OpenFlags, backup::Backup};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

/// Required core SQLite stores included in every state snapshot.
pub const CORE_STORES: &[&str] = &["devices", "packages", "profiles"];

/// Optional managed SQLite stores supported in state snapshots.
pub const OPTIONAL_STORES: &[&str] = &[
    "points",
    "plugins",
    "history",
    "videos",
    "emergencies",
    "geofences",
];

/// Every managed SQLite store accepted in snapshots and manifests (canonical order).
pub const ALLOWED_STORES: &[&str] = &[
    "devices",
    "packages",
    "profiles",
    "points",
    "plugins",
    "history",
    "videos",
    "emergencies",
    "geofences",
];

/// Exact contents written to the atomic `COMPLETE` marker file.
pub const COMPLETE_MARKER: &str = "rusty-tak-state-v1\n";

/// Current manifest schema version.
pub const MANIFEST_VERSION: u64 = 1;

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const COPY_BUFFER_BYTES: usize = 64 * 1024;

/// Parameters for `rusty-tak state backup`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupRequest {
    /// Explicit operator assertion that the server and all CLI writers are stopped.
    pub writers_stopped: bool,
    /// Map of logical store name (from [`ALLOWED_STORES`]) to source SQLite file path.
    pub stores: BTreeMap<String, PathBuf>,
    /// New destination directory to create exclusively with `0o700` permissions.
    pub out: PathBuf,
}

/// Parameters for `rusty-tak state restore`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreRequest {
    /// Explicit operator assertion that the server and all CLI writers are stopped.
    pub writers_stopped: bool,
    /// Existing completed snapshot directory containing `COMPLETE` and `manifest.json`.
    pub from: PathBuf,
    /// New destination directory to create exclusively with `0o700` permissions.
    pub out: PathBuf,
}

/// One validated store entry inside `manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreEntry {
    pub filename: String,
    pub sha256: String,
    pub bytes: u64,
}

/// Parsed and validated state backup manifest (`manifest.json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: u64,
    pub stores: BTreeMap<String, StoreEntry>,
}

impl Manifest {
    fn to_json_bytes(&self) -> io::Result<Vec<u8>> {
        let mut stores_obj = Map::new();
        for (name, entry) in &self.stores {
            stores_obj.insert(
                name.clone(),
                json!({
                    "filename": entry.filename,
                    "sha256": entry.sha256,
                    "bytes": entry.bytes,
                }),
            );
        }
        let value = json!({
            "version": self.version,
            "stores": Value::Object(stores_obj),
        });
        let mut rendered = serde_json::to_string_pretty(&value)
            .map_err(|e| io::Error::other(format!("failed to serialize manifest: {e}")))?;
        rendered.push('\n');
        Ok(rendered.into_bytes())
    }

    fn parse(bytes: &[u8]) -> io::Result<Self> {
        let root: Value = serde_json::from_slice(bytes)
            .map_err(|_| invalid_data("unsupported backup manifest: invalid JSON"))?;
        let obj = root
            .as_object()
            .ok_or_else(|| invalid_data("unsupported backup manifest: root must be an object"))?;
        for key in obj.keys() {
            if key != "version" && key != "stores" {
                return Err(invalid_data(format!(
                    "unsupported backup manifest: unexpected field '{key}'"
                )));
            }
        }
        let version = obj
            .get("version")
            .and_then(Value::as_u64)
            .ok_or_else(|| invalid_data("unsupported backup manifest: missing version"))?;
        if version != MANIFEST_VERSION {
            return Err(invalid_data(format!(
                "unsupported backup manifest version: {version}"
            )));
        }
        let stores_obj = obj
            .get("stores")
            .and_then(Value::as_object)
            .ok_or_else(|| invalid_data("unsupported backup manifest: missing stores object"))?;

        let mut stores = BTreeMap::new();
        for (name, entry_val) in stores_obj {
            if !ALLOWED_STORES.contains(&name.as_str()) {
                return Err(invalid_data(format!(
                    "unsupported backup manifest: unknown store '{name}'"
                )));
            }
            let entry_obj = entry_val.as_object().ok_or_else(|| {
                invalid_data(format!(
                    "unsupported backup manifest: store '{name}' must be an object"
                ))
            })?;
            for key in entry_obj.keys() {
                if !matches!(key.as_str(), "filename" | "sha256" | "bytes") {
                    return Err(invalid_data(format!(
                        "unsupported backup manifest: unexpected field '{key}' in store '{name}'"
                    )));
                }
            }
            let filename = entry_obj
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    invalid_data(format!(
                        "unsupported backup manifest: missing filename for store '{name}'"
                    ))
                })?;
            validate_manifest_filename(name, filename)?;
            let sha256 = entry_obj
                .get("sha256")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    invalid_data(format!(
                        "unsupported backup manifest: missing sha256 for store '{name}'"
                    ))
                })?;
            if !is_sha256_hex(sha256) {
                return Err(invalid_data(format!(
                    "unsupported backup manifest: invalid sha256 for store '{name}'"
                )));
            }
            let byte_len = entry_obj
                .get("bytes")
                .and_then(Value::as_u64)
                .ok_or_else(|| {
                    invalid_data(format!(
                        "unsupported backup manifest: missing bytes for store '{name}'"
                    ))
                })?;
            stores.insert(
                name.clone(),
                StoreEntry {
                    filename: filename.to_owned(),
                    sha256: sha256.to_owned(),
                    bytes: byte_len,
                },
            );
        }

        for core in CORE_STORES {
            if !stores.contains_key(*core) {
                return Err(invalid_data(format!(
                    "unsupported backup manifest: missing core store '{core}'"
                )));
            }
        }

        Ok(Self { version, stores })
    }
}

fn invalid_input(msg: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, msg.into())
}

fn invalid_data(msg: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, msg.into())
}

fn sqlite_error(context: &str, err: rusqlite::Error) -> io::Error {
    io::Error::other(format!("{context}: {err}"))
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_manifest_filename(store_name: &str, filename: &str) -> io::Result<()> {
    if filename.is_empty()
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains('\0')
        || filename == "."
        || filename == ".."
    {
        return Err(invalid_data(format!(
            "invalid backup filename for store '{store_name}': path traversal rejected"
        )));
    }
    let mut components = Path::new(filename).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(part)), None) if part == store_name => Ok(()),
        _ => Err(invalid_data(format!(
            "invalid backup filename for store '{store_name}': filename must match store name"
        ))),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = ring::digest::digest(&SHA256, bytes);
    encode_hex(digest.as_ref())
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn digest_and_size(path: &Path) -> io::Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut ctx = Context::new(&SHA256);
    let mut buf = vec![0u8; COPY_BUFFER_BYTES];
    let mut total: u64 = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    let digest = ctx.finish();
    Ok((encode_hex(digest.as_ref()), total))
}

fn integrity_check(conn: &Connection, store_name: &str) -> io::Result<()> {
    let mut stmt = conn
        .prepare("PRAGMA integrity_check")
        .map_err(|e| sqlite_error(&format!("SQLite integrity check failed ({store_name})"), e))?;
    let rows: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| sqlite_error(&format!("SQLite integrity check failed ({store_name})"), e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| sqlite_error(&format!("SQLite integrity check failed ({store_name})"), e))?;
    if rows.len() == 1 && rows[0] == "ok" {
        Ok(())
    } else {
        Err(invalid_data(format!(
            "SQLite integrity check failed: {store_name}"
        )))
    }
}

fn open_readonly_sqlite(path: &Path, store_name: &str) -> io::Result<Connection> {
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| sqlite_error(&format!("failed to open SQLite store '{store_name}'"), e))
}

fn set_private_file_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn create_exclusive_private_dir(destination: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(destination)?;
    #[cfg(unix)]
    fs::set_permissions(destination, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn create_exclusive_private_file(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let file = opts.open(path)?;
    set_private_file_permissions(path)?;
    Ok(file)
}

fn write_and_sync_new_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = create_exclusive_private_file(path)?;
    file.write_all(contents)?;
    file.sync_all()?;
    Ok(())
}

fn sync_file(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

fn publish_complete_marker(destination: &Path) -> io::Result<()> {
    sync_dir(destination)?;
    write_and_sync_new_file(&destination.join("COMPLETE"), COMPLETE_MARKER.as_bytes())?;
    sync_dir(destination)?;
    if let Some(parent) = destination.parent() {
        let parent_dir = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        sync_dir(parent_dir)?;
    }
    Ok(())
}

fn copy_regular_file(src: &Path, dst: &Path) -> io::Result<()> {
    let mut reader = File::open(src)?;
    let mut writer = create_exclusive_private_file(dst)?;
    let mut buf = vec![0u8; COPY_BUFFER_BYTES];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
    }
    writer.sync_all()?;
    Ok(())
}

fn read_regular_file_bounded(path: &Path, max_bytes: u64, label: &str) -> io::Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(invalid_data(format!("{label} must be a regular file")));
    }
    if meta.len() > max_bytes {
        return Err(invalid_data(format!("{label} exceeds size limit")));
    }
    let file = File::open(path)?;
    let mut out = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take(max_bytes + 1).read_to_end(&mut out)?;
    if (out.len() as u64) > max_bytes {
        return Err(invalid_data(format!("{label} exceeds size limit")));
    }
    Ok(out)
}

/// Snapshot all configured stopped SQLite stores into a new private directory.
pub fn backup(request: &BackupRequest) -> io::Result<Manifest> {
    match backup_inner(request) {
        Ok((manifest, manifest_sha256)) => {
            crate::audit::record("state_backup", "committed", Some(&manifest_sha256), None);
            Ok(manifest)
        }
        Err(err) => {
            crate::audit::record("state_backup", "failed", None, None);
            Err(err)
        }
    }
}

fn backup_inner(request: &BackupRequest) -> io::Result<(Manifest, String)> {
    if !request.writers_stopped {
        return Err(invalid_input(
            "state backup requires --writers-stopped after stopping the server and all writers",
        ));
    }
    for name in request.stores.keys() {
        if !ALLOWED_STORES.contains(&name.as_str()) {
            return Err(invalid_input(format!("unknown store '{name}'")));
        }
    }
    for core in CORE_STORES {
        if !request.stores.contains_key(*core) {
            return Err(invalid_input(format!(
                "missing required core store '--{core}'"
            )));
        }
    }

    // Exclusive creation: neither a working dataset nor a previous failed attempt
    // can be overwritten. Completion is published only after all files validate.
    create_exclusive_private_dir(&request.out)?;

    let mut entries = BTreeMap::new();
    for &name in ALLOWED_STORES {
        let Some(source) = request.stores.get(name) else {
            continue;
        };
        let meta = fs::metadata(source).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("cannot access source store '{name}': {e}"),
            )
        })?;
        if !meta.is_file() {
            return Err(invalid_input(format!(
                "source store '{name}' must be a regular file"
            )));
        }

        let target = request.out.join(name);
        {
            // SQLite backup API includes committed WAL frames and recovers
            // journals while reading the stopped source read-only.
            let src = open_readonly_sqlite(source, name)?;
            integrity_check(&src, name)?;
            let mut dst = Connection::open_with_flags(
                &target,
                OpenFlags::SQLITE_OPEN_READ_WRITE
                    | OpenFlags::SQLITE_OPEN_CREATE
                    | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(|e| sqlite_error(&format!("failed to create backup store '{name}'"), e))?;
            {
                let backup = Backup::new(&src, &mut dst).map_err(|e| {
                    sqlite_error(&format!("failed to start backup for '{name}'"), e)
                })?;
                backup
                    .run_to_completion(100, Duration::from_millis(5), None)
                    .map_err(|e| sqlite_error(&format!("SQLite backup failed for '{name}'"), e))?;
            }
        }

        set_private_file_permissions(&target)?;
        {
            let verify_conn = open_readonly_sqlite(&target, name)?;
            integrity_check(&verify_conn, name)?;
        }
        sync_file(&target)?;
        let (sha256, bytes) = digest_and_size(&target)?;
        entries.insert(
            name.to_owned(),
            StoreEntry {
                filename: name.to_owned(),
                sha256,
                bytes,
            },
        );
    }

    let manifest = Manifest {
        version: MANIFEST_VERSION,
        stores: entries,
    };
    let manifest_bytes = manifest.to_json_bytes()?;
    let manifest_sha256 = sha256_hex(&manifest_bytes);
    write_and_sync_new_file(&request.out.join("manifest.json"), &manifest_bytes)?;
    publish_complete_marker(&request.out)?;
    Ok((manifest, manifest_sha256))
}

/// Restore a verified state snapshot into a new private directory.
pub fn restore(request: &RestoreRequest) -> io::Result<Manifest> {
    restore_with_store_hook(request, |_| Ok(()))
}

/// Internal test seam allowing deterministic interruption tests after each store copy.
#[doc(hidden)]
pub fn restore_with_store_hook<F>(request: &RestoreRequest, after_store: F) -> io::Result<Manifest>
where
    F: FnMut(&str) -> io::Result<()>,
{
    match restore_inner(request, after_store) {
        Ok((manifest, manifest_sha256)) => {
            crate::audit::record("state_restore", "committed", Some(&manifest_sha256), None);
            Ok(manifest)
        }
        Err(err) => {
            crate::audit::record("state_restore", "failed", None, None);
            Err(err)
        }
    }
}

fn restore_inner<F>(request: &RestoreRequest, mut after_store: F) -> io::Result<(Manifest, String)>
where
    F: FnMut(&str) -> io::Result<()>,
{
    if !request.writers_stopped {
        return Err(invalid_input(
            "state restore requires --writers-stopped after stopping the server and all writers",
        ));
    }

    let complete_path = request.from.join("COMPLETE");
    let complete_bytes = read_regular_file_bounded(&complete_path, 64, "COMPLETE marker")
        .map_err(|_| invalid_data("backup is incomplete"))?;
    if complete_bytes != COMPLETE_MARKER.as_bytes() {
        return Err(invalid_data("backup is incomplete"));
    }

    let manifest_path = request.from.join("manifest.json");
    let manifest_bytes =
        read_regular_file_bounded(&manifest_path, MAX_MANIFEST_BYTES, "backup manifest")?;
    let manifest = Manifest::parse(&manifest_bytes)?;
    let manifest_sha256 = sha256_hex(&manifest_bytes);

    // Create destination exclusively so neither a live dataset nor a partial
    // prior attempt can ever be overwritten.
    create_exclusive_private_dir(&request.out)?;

    for &name in ALLOWED_STORES {
        let Some(entry) = manifest.stores.get(name) else {
            continue;
        };
        let src_file = request.from.join(&entry.filename);
        let src_meta = fs::symlink_metadata(&src_file).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("missing backup store '{name}' in snapshot: {e}"),
            )
        })?;
        if !src_meta.file_type().is_file() {
            return Err(invalid_data("backup stores must be regular files"));
        }

        let dst_file = request.out.join(&entry.filename);
        copy_regular_file(&src_file, &dst_file)?;
        let (actual_sha256, actual_bytes) = digest_and_size(&dst_file)?;
        if actual_bytes != entry.bytes || actual_sha256 != entry.sha256 {
            return Err(invalid_data(format!("digest mismatch: {name}")));
        }
        {
            let verify_conn = open_readonly_sqlite(&dst_file, name)?;
            integrity_check(&verify_conn, name)?;
        }
        sync_file(&dst_file)?;
        after_store(name)?;
    }

    write_and_sync_new_file(&request.out.join("manifest.json"), &manifest_bytes)?;
    publish_complete_marker(&request.out)?;
    Ok((manifest, manifest_sha256))
}

const STATE_USAGE: &str = "Usage: rusty-tak state backup --writers-stopped --devices PATH --packages PATH --profiles PATH [--points PATH] [--plugins PATH] [--history PATH] [--videos PATH] [--emergencies PATH] [--geofences PATH] --out DIR\n       rusty-tak state restore --writers-stopped --from DIR --out DIR";

/// Local operator CLI entrypoint for `rusty-tak state backup|restore`.
pub fn command(args: &[String]) -> io::Result<()> {
    let Some((action, rest)) = args.split_first() else {
        return Err(invalid_input(STATE_USAGE));
    };
    if action == "--help" || action == "-h" {
        println!("{STATE_USAGE}");
        return Ok(());
    }
    if rest.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{STATE_USAGE}");
        return Ok(());
    }

    match action.as_str() {
        "backup" => {
            let mut writers_stopped = false;
            let mut stores = BTreeMap::new();
            let mut out: Option<PathBuf> = None;
            let mut i = 0;
            while i < rest.len() {
                let flag = rest[i].as_str();
                if flag == "--writers-stopped" {
                    if writers_stopped {
                        return Err(invalid_input("duplicate option --writers-stopped"));
                    }
                    writers_stopped = true;
                    i += 1;
                    continue;
                }
                if !flag.starts_with("--") || i + 1 >= rest.len() {
                    return Err(invalid_input(STATE_USAGE));
                }
                let value = &rest[i + 1];
                if value.starts_with("--") {
                    return Err(invalid_input(format!(
                        "missing value for {flag}\n{STATE_USAGE}"
                    )));
                }
                if flag == "--out" {
                    if out.replace(PathBuf::from(value)).is_some() {
                        return Err(invalid_input("duplicate option --out"));
                    }
                } else if let Some(store_name) = flag.strip_prefix("--")
                    && ALLOWED_STORES.contains(&store_name)
                {
                    if stores
                        .insert(store_name.to_owned(), PathBuf::from(value))
                        .is_some()
                    {
                        return Err(invalid_input(format!("duplicate option {flag}")));
                    }
                } else {
                    return Err(invalid_input(format!(
                        "unknown option {flag}\n{STATE_USAGE}"
                    )));
                }
                i += 2;
            }
            let out = out.ok_or_else(|| invalid_input(format!("missing --out\n{STATE_USAGE}")))?;
            let req = BackupRequest {
                writers_stopped,
                stores,
                out,
            };
            backup(&req).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("{e}\nIncomplete destinations must not be activated."),
                )
            })?;
            println!("Complete: {}", req.out.display());
            Ok(())
        }
        "restore" => {
            let mut writers_stopped = false;
            let mut from: Option<PathBuf> = None;
            let mut out: Option<PathBuf> = None;
            let mut i = 0;
            while i < rest.len() {
                let flag = rest[i].as_str();
                if flag == "--writers-stopped" {
                    if writers_stopped {
                        return Err(invalid_input("duplicate option --writers-stopped"));
                    }
                    writers_stopped = true;
                    i += 1;
                    continue;
                }
                if !flag.starts_with("--") || i + 1 >= rest.len() {
                    return Err(invalid_input(STATE_USAGE));
                }
                let value = &rest[i + 1];
                if value.starts_with("--") {
                    return Err(invalid_input(format!(
                        "missing value for {flag}\n{STATE_USAGE}"
                    )));
                }
                match flag {
                    "--from" => {
                        if from.replace(PathBuf::from(value)).is_some() {
                            return Err(invalid_input("duplicate option --from"));
                        }
                    }
                    "--out" => {
                        if out.replace(PathBuf::from(value)).is_some() {
                            return Err(invalid_input("duplicate option --out"));
                        }
                    }
                    _ => {
                        return Err(invalid_input(format!(
                            "unknown option {flag}\n{STATE_USAGE}"
                        )));
                    }
                }
                i += 2;
            }
            let from =
                from.ok_or_else(|| invalid_input(format!("missing --from\n{STATE_USAGE}")))?;
            let out = out.ok_or_else(|| invalid_input(format!("missing --out\n{STATE_USAGE}")))?;
            let req = RestoreRequest {
                writers_stopped,
                from,
                out,
            };
            restore(&req).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("{e}\nIncomplete destinations must not be activated."),
                )
            })?;
            println!("Complete: {}", req.out.display());
            Ok(())
        }
        _ => Err(invalid_input(STATE_USAGE)),
    }
}
