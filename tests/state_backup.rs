use rusqlite::Connection;
use rusty_tak::state_backup::{
    ALLOWED_STORES, CORE_STORES, OPTIONAL_STORES, RestoreRequest, restore_with_store_hook,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};

fn rusty_tak_bin() -> &'static str {
    env!("CARGO_BIN_EXE_rusty-tak")
}

fn create_wal_blob_db(path: &Path, payload: &[u8]) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.execute("CREATE TABLE fixture(value BLOB)", [])
        .unwrap();
    conn.execute("INSERT INTO fixture VALUES(?1)", [payload])
        .unwrap();
    conn
}

fn create_wal_text_db(path: &Path, payload: &str) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.execute("CREATE TABLE fixture(value TEXT)", [])
        .unwrap();
    conn.execute("INSERT INTO fixture VALUES(?1)", [payload])
        .unwrap();
    conn
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn make_valid_snapshot(root: &Path) -> std::path::PathBuf {
    let mut conns = Vec::new();
    for &name in CORE_STORES {
        conns.push(create_wal_text_db(&root.join(name), &format!("val-{name}")));
    }
    drop(conns);
    let snapshot = root.join("snapshot");
    let output = Command::new(rusty_tak_bin())
        .args(["state", "backup", "--writers-stopped"])
        .arg("--devices")
        .arg(root.join("devices"))
        .arg("--packages")
        .arg(root.join("packages"))
        .arg("--profiles")
        .arg(root.join("profiles"))
        .arg("--out")
        .arg(&snapshot)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "backup failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    snapshot
}

/// Child helper for testing real `SIGKILL` interruption mid-restore without
/// exposing any interruption hook in the production `rusty-tak` binary.
#[test]
fn interrupted_restore_child_helper() {
    let Ok(from) = std::env::var("RUSTY_TAK_TEST_INTERRUPT_SRC") else {
        return;
    };
    let out = std::env::var("RUSTY_TAK_TEST_INTERRUPT_DST").unwrap();
    let req = RestoreRequest {
        writers_stopped: true,
        from: from.into(),
        out: out.into(),
    };
    let _ = restore_with_store_hook(&req, |_store| {
        println!("first store copied");
        std::io::stdout().flush().unwrap();
        loop {
            thread::sleep(Duration::from_secs(60));
        }
    });
}

#[test]
fn wal_interruption_corruption_and_no_overwrite() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    // Open WAL-mode databases and keep connections alive (no active writer) so
    // committed WAL sidecars remain present during backup.
    let mut connections = Vec::new();
    for &name in CORE_STORES {
        let db_path = root.join(name);
        let conn = create_wal_blob_db(&db_path, b"synthetic blob");
        assert!(
            Path::new(&format!("{}-wal", db_path.display())).exists(),
            "expected WAL sidecar for {name}"
        );
        connections.push(conn);
    }

    let snapshot = root.join("backup");
    let backup_out = Command::new(rusty_tak_bin())
        .args(["state", "backup", "--writers-stopped"])
        .arg("--devices")
        .arg(root.join("devices"))
        .arg("--packages")
        .arg(root.join("packages"))
        .arg("--profiles")
        .arg(root.join("profiles"))
        .arg("--out")
        .arg(&snapshot)
        .output()
        .unwrap();
    assert!(
        backup_out.status.success(),
        "backup failed: {}",
        String::from_utf8_lossy(&backup_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&backup_out.stdout).contains("Complete:"),
        "expected Complete output"
    );

    // Check private permissions and manifest/marker format.
    #[cfg(unix)]
    {
        assert_eq!(
            fs::metadata(&snapshot).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for file in [
            "devices",
            "packages",
            "profiles",
            "manifest.json",
            "COMPLETE",
        ] {
            assert_eq!(
                fs::metadata(snapshot.join(file))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600,
                "expected 0600 on {file}"
            );
        }
    }
    assert_eq!(
        fs::read_to_string(snapshot.join("COMPLETE")).unwrap(),
        "rusty-tak-state-v1\n"
    );
    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(snapshot.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["version"], 1);
    for &name in CORE_STORES {
        let entry = &manifest["stores"][name];
        assert_eq!(entry["filename"], name);
        let sha = entry["sha256"].as_str().unwrap();
        assert_eq!(sha.len(), 64);
        let expected_bytes = fs::metadata(snapshot.join(name)).unwrap().len();
        assert_eq!(entry["bytes"].as_u64().unwrap(), expected_bytes);
    }

    // Spawn a real subprocess and SIGKILL it after the first store is copied.
    let partial = root.join("interrupted");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "interrupted_restore_child_helper", "--nocapture"])
        .env("RUSTY_TAK_TEST_INTERRUPT_SRC", &snapshot)
        .env("RUSTY_TAK_TEST_INTERRUPT_DST", &partial)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut saw_marker = false;
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap() > 0 {
        if line.trim() == "first store copied" {
            saw_marker = true;
            break;
        }
        line.clear();
    }
    assert!(saw_marker, "interrupted child never emitted progress line");
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(
        !partial.join("COMPLETE").exists(),
        "interrupted restore must never publish COMPLETE"
    );

    // Originals still contain committed WAL rows.
    for conn in &connections {
        let val: Vec<u8> = conn
            .query_row("SELECT value FROM fixture", [], |r| r.get(0))
            .unwrap();
        assert_eq!(val, b"synthetic blob");
    }

    // Full restore into a new directory succeeds and preserves committed WAL rows.
    let restored = root.join("restored");
    let restore_out = Command::new(rusty_tak_bin())
        .args(["state", "restore", "--writers-stopped", "--from"])
        .arg(&snapshot)
        .arg("--out")
        .arg(&restored)
        .output()
        .unwrap();
    assert!(
        restore_out.status.success(),
        "restore failed: {}",
        String::from_utf8_lossy(&restore_out.stderr)
    );
    assert_eq!(
        fs::read_to_string(restored.join("COMPLETE")).unwrap(),
        "rusty-tak-state-v1\n"
    );
    for &name in CORE_STORES {
        let conn = Connection::open(restored.join(name)).unwrap();
        let val: Vec<u8> = conn
            .query_row("SELECT value FROM fixture", [], |r| r.get(0))
            .unwrap();
        assert_eq!(val, b"synthetic blob");
    }

    // Refuses to overwrite an existing restored directory.
    let overwrite_out = Command::new(rusty_tak_bin())
        .args(["state", "restore", "--writers-stopped", "--from"])
        .arg(&snapshot)
        .arg("--out")
        .arg(&restored)
        .output()
        .unwrap();
    assert!(!overwrite_out.status.success());

    // Tampered store checksum is rejected and leaves no COMPLETE marker.
    fs::write(snapshot.join("profiles"), b"damaged").unwrap();
    let bad = root.join("bad");
    let bad_out = Command::new(rusty_tak_bin())
        .args(["state", "restore", "--writers-stopped", "--from"])
        .arg(&snapshot)
        .arg("--out")
        .arg(&bad)
        .output()
        .unwrap();
    assert!(!bad_out.status.success());
    assert!(
        String::from_utf8_lossy(&bad_out.stderr).contains("digest mismatch"),
        "expected digest mismatch error, got: {}",
        String::from_utf8_lossy(&bad_out.stderr)
    );
    assert!(!bad.join("COMPLETE").exists());
    assert!(restored.join("COMPLETE").exists());

    drop(connections);
}

#[test]
fn all_optional_stores_backup_and_restore() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    for expected in [
        "points",
        "plugins",
        "history",
        "videos",
        "emergencies",
        "geofences",
    ] {
        assert!(
            OPTIONAL_STORES.contains(&expected),
            "missing optional store {expected}"
        );
    }

    let mut connections = Vec::new();
    for &name in ALLOWED_STORES {
        let conn = create_wal_text_db(&root.join(name), &format!("data-{name}"));
        connections.push(conn);
    }

    let snapshot = root.join("backup-all-stores");
    let mut cmd = Command::new(rusty_tak_bin());
    cmd.args(["state", "backup", "--writers-stopped"]);
    for &name in ALLOWED_STORES {
        cmd.arg(format!("--{name}")).arg(root.join(name));
    }
    cmd.arg("--out").arg(&snapshot);
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "backup failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(snapshot.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["stores"].as_object().unwrap().len(),
        ALLOWED_STORES.len()
    );

    let restored = root.join("restored-all-stores");
    let restore_out = Command::new(rusty_tak_bin())
        .args(["state", "restore", "--writers-stopped", "--from"])
        .arg(&snapshot)
        .arg("--out")
        .arg(&restored)
        .output()
        .unwrap();
    assert!(
        restore_out.status.success(),
        "restore failed: {}",
        String::from_utf8_lossy(&restore_out.stderr)
    );

    for &name in ALLOWED_STORES {
        let conn = Connection::open(restored.join(name)).unwrap();
        let val: String = conn
            .query_row("SELECT value FROM fixture", [], |r| r.get(0))
            .unwrap();
        assert_eq!(val, format!("data-{name}"));
    }

    drop(connections);
}

#[test]
fn refuses_missing_writers_stopped_and_existing_out_dir() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let snapshot = make_valid_snapshot(root);

    // Backup without --writers-stopped
    let no_gate_backup = root.join("no-gate-backup");
    let out = Command::new(rusty_tak_bin())
        .args(["state", "backup"])
        .arg("--devices")
        .arg(root.join("devices"))
        .arg("--packages")
        .arg(root.join("packages"))
        .arg("--profiles")
        .arg(root.join("profiles"))
        .arg("--out")
        .arg(&no_gate_backup)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--writers-stopped"));
    assert!(!no_gate_backup.exists());

    // Restore without --writers-stopped
    let no_gate_restore = root.join("no-gate-restore");
    let out = Command::new(rusty_tak_bin())
        .args(["state", "restore", "--from"])
        .arg(&snapshot)
        .arg("--out")
        .arg(&no_gate_restore)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--writers-stopped"));
    assert!(!no_gate_restore.exists());

    // Backup into an existing directory refuses without modifying existing files
    let existing = root.join("existing");
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("keep.txt"), b"untouched").unwrap();
    let out = Command::new(rusty_tak_bin())
        .args(["state", "backup", "--writers-stopped"])
        .arg("--devices")
        .arg(root.join("devices"))
        .arg("--packages")
        .arg(root.join("packages"))
        .arg("--profiles")
        .arg(root.join("profiles"))
        .arg("--out")
        .arg(&existing)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(fs::read(existing.join("keep.txt")).unwrap(), b"untouched");
    assert!(!existing.join("COMPLETE").exists());
}

#[test]
fn rejects_corrupt_sqlite_on_backup_and_restore() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    // Corrupt source file rejected on backup
    create_wal_text_db(&root.join("devices"), "ok");
    create_wal_text_db(&root.join("packages"), "ok");
    fs::write(root.join("profiles"), b"not a valid sqlite database file").unwrap();

    let failed_backup = root.join("failed-backup");
    let out = Command::new(rusty_tak_bin())
        .args(["state", "backup", "--writers-stopped"])
        .arg("--devices")
        .arg(root.join("devices"))
        .arg("--packages")
        .arg(root.join("packages"))
        .arg("--profiles")
        .arg(root.join("profiles"))
        .arg("--out")
        .arg(&failed_backup)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!failed_backup.join("COMPLETE").exists());

    // Corrupt SQLite file with matching forged manifest digest still rejected by integrity_check on restore
    let forged = root.join("forged-snapshot");
    fs::create_dir(&forged).unwrap();
    fs::copy(root.join("devices"), forged.join("devices")).unwrap();
    fs::copy(root.join("packages"), forged.join("packages")).unwrap();
    let corrupt_bytes = b"this is not a valid sqlite database";
    fs::write(forged.join("profiles"), corrupt_bytes).unwrap();
    let devices_bytes = fs::read(forged.join("devices")).unwrap();
    let packages_bytes = fs::read(forged.join("packages")).unwrap();
    let forged_manifest = json!({
        "version": 1,
        "stores": {
            "devices": { "filename": "devices", "sha256": sha256_hex(&devices_bytes), "bytes": devices_bytes.len() },
            "packages": { "filename": "packages", "sha256": sha256_hex(&packages_bytes), "bytes": packages_bytes.len() },
            "profiles": { "filename": "profiles", "sha256": sha256_hex(corrupt_bytes), "bytes": corrupt_bytes.len() },
        }
    });
    fs::write(
        forged.join("manifest.json"),
        serde_json::to_string_pretty(&forged_manifest).unwrap(),
    )
    .unwrap();
    fs::write(forged.join("COMPLETE"), "rusty-tak-state-v1\n").unwrap();

    let forged_out = root.join("forged-restore");
    let out = Command::new(rusty_tak_bin())
        .args(["state", "restore", "--writers-stopped", "--from"])
        .arg(&forged)
        .arg("--out")
        .arg(&forged_out)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!forged_out.join("COMPLETE").exists());
}

#[test]
fn rejects_missing_or_invalid_complete_marker_and_symlinks() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let snapshot = make_valid_snapshot(root);

    // 1. Missing COMPLETE marker
    fs::remove_file(snapshot.join("COMPLETE")).unwrap();
    let dest1 = root.join("dest-missing-complete");
    let out = Command::new(rusty_tak_bin())
        .args(["state", "restore", "--writers-stopped", "--from"])
        .arg(&snapshot)
        .arg("--out")
        .arg(&dest1)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("incomplete"));
    assert!(!dest1.exists());

    // 2. Wrong COMPLETE marker content
    fs::write(snapshot.join("COMPLETE"), "rusty-tak-state-v1").unwrap();
    let dest2 = root.join("dest-wrong-complete");
    let out = Command::new(rusty_tak_bin())
        .args(["state", "restore", "--writers-stopped", "--from"])
        .arg(&snapshot)
        .arg("--out")
        .arg(&dest2)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("incomplete"));
    assert!(!dest2.exists());

    // 3. Symlink store inside snapshot rejected on Unix
    #[cfg(unix)]
    {
        fs::write(snapshot.join("COMPLETE"), "rusty-tak-state-v1\n").unwrap();
        fs::remove_file(snapshot.join("profiles")).unwrap();
        symlink(root.join("profiles"), snapshot.join("profiles")).unwrap();
        let dest3 = root.join("dest-symlink-store");
        let out = Command::new(rusty_tak_bin())
            .args(["state", "restore", "--writers-stopped", "--from"])
            .arg(&snapshot)
            .arg("--out")
            .arg(&dest3)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("regular files"));
        assert!(!dest3.join("COMPLETE").exists());
    }
}

#[test]
fn rejects_unknown_stores_and_path_traversal_in_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let snapshot = make_valid_snapshot(root);
    let valid_manifest: Value =
        serde_json::from_str(&fs::read_to_string(snapshot.join("manifest.json")).unwrap()).unwrap();

    let mut bad_cases: Vec<(&str, Value)> = Vec::new();

    // Unknown store name
    let mut m_unknown = valid_manifest.clone();
    m_unknown["stores"]["evil"] = valid_manifest["stores"]["devices"].clone();
    m_unknown["stores"]["evil"]["filename"] = json!("evil");
    bad_cases.push(("unknown-store", m_unknown));

    // Path traversal filename "../devices"
    let mut m_traversal = valid_manifest.clone();
    m_traversal["stores"]["devices"]["filename"] = json!("../devices");
    bad_cases.push(("traversal-dotdot", m_traversal));

    // Absolute path filename
    let mut m_abs = valid_manifest.clone();
    m_abs["stores"]["devices"]["filename"] = json!("/etc/passwd");
    bad_cases.push(("traversal-abs", m_abs));

    // Cross-store filename aliasing
    let mut m_alias = valid_manifest.clone();
    m_alias["stores"]["devices"]["filename"] = json!("packages");
    bad_cases.push(("cross-store-alias", m_alias));

    // Unsupported version
    let mut m_version = valid_manifest.clone();
    m_version["version"] = json!(2);
    bad_cases.push(("bad-version", m_version));

    // Missing core store
    let mut m_missing_core = valid_manifest.clone();
    m_missing_core["stores"]
        .as_object_mut()
        .unwrap()
        .remove("profiles");
    bad_cases.push(("missing-core", m_missing_core));

    // Unexpected top-level field
    let mut m_extra_top = valid_manifest.clone();
    m_extra_top["extra"] = json!(true);
    bad_cases.push(("extra-top-field", m_extra_top));

    for (label, manifest_json) in bad_cases {
        fs::write(
            snapshot.join("manifest.json"),
            serde_json::to_string_pretty(&manifest_json).unwrap(),
        )
        .unwrap();
        let dest = root.join(format!("reject-{label}"));
        let out = Command::new(rusty_tak_bin())
            .args(["state", "restore", "--writers-stopped", "--from"])
            .arg(&snapshot)
            .arg("--out")
            .arg(&dest)
            .output()
            .unwrap();
        assert!(!out.status.success(), "case {label} unexpectedly succeeded");
        assert!(
            !dest.join("COMPLETE").exists(),
            "case {label} created COMPLETE"
        );
    }
}

#[test]
fn audit_logs_emit_local_cli_without_host_paths() {
    let temp = tempfile::tempdir().unwrap();
    let sentinel = temp.path().join("sentinel-host-path-xyz987");
    fs::create_dir(&sentinel).unwrap();

    for &name in CORE_STORES {
        create_wal_text_db(&sentinel.join(name), name);
    }

    let snapshot = sentinel.join("snap");
    let backup_out = Command::new(rusty_tak_bin())
        .args(["state", "backup", "--writers-stopped"])
        .arg("--devices")
        .arg(sentinel.join("devices"))
        .arg("--packages")
        .arg(sentinel.join("packages"))
        .arg("--profiles")
        .arg(sentinel.join("profiles"))
        .arg("--out")
        .arg(&snapshot)
        .output()
        .unwrap();
    assert!(backup_out.status.success());
    let backup_stderr = String::from_utf8_lossy(&backup_out.stderr);
    let backup_audit: Vec<&str> = backup_stderr
        .lines()
        .filter(|l| l.starts_with("audit_v1 "))
        .collect();
    assert!(
        backup_audit.iter().any(|l| l.contains("event=state_backup")
            && l.contains("outcome=committed")
            && l.contains("actor=local_cli")),
        "missing expected state_backup audit line: {backup_stderr}"
    );
    for line in &backup_audit {
        assert!(
            !line.contains("sentinel-host-path-xyz987"),
            "audit line leaked host path: {line}"
        );
    }

    let restored = sentinel.join("restored");
    let restore_out = Command::new(rusty_tak_bin())
        .args(["state", "restore", "--writers-stopped", "--from"])
        .arg(&snapshot)
        .arg("--out")
        .arg(&restored)
        .output()
        .unwrap();
    assert!(restore_out.status.success());
    let restore_stderr = String::from_utf8_lossy(&restore_out.stderr);
    let restore_audit: Vec<&str> = restore_stderr
        .lines()
        .filter(|l| l.starts_with("audit_v1 "))
        .collect();
    assert!(
        restore_audit
            .iter()
            .any(|l| l.contains("event=state_restore")
                && l.contains("outcome=committed")
                && l.contains("actor=local_cli")),
        "missing expected state_restore audit line: {restore_stderr}"
    );
    for line in &restore_audit {
        assert!(
            !line.contains("sentinel-host-path-xyz987"),
            "audit line leaked host path: {line}"
        );
    }
}
