use rusty_tak::{device::Store, directory};

#[test]
fn fresh_https_admission_fails_closed_on_config_loss_and_cached_mode_stays_local() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("store.sqlite");
    let cached = Store::init(&path).unwrap();
    let id = rusty_tak::device::identity(b"verified leaf");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("INSERT INTO devices VALUES (?1,1)", [&id])
        .unwrap();
    db.execute_batch("INSERT INTO devices VALUES ('local',1); INSERT INTO channels VALUES ('blue'); CREATE TABLE directory_leases(device TEXT PRIMARY KEY, dn TEXT, expires INTEGER, generation INTEGER);").unwrap();
    db.execute(
        "INSERT INTO directory_leases VALUES (?1,'uid=a',unixepoch()+60,1)",
        [&id],
    )
    .unwrap();
    db.execute("INSERT INTO memberships VALUES ('blue',?1,1,1)", [&id])
        .unwrap();
    let request = rusty_tak::https::Request {
        method: "GET".into(),
        target: "/api/version".into(),
        headers: vec![],
        body: vec![],
        verified_client_leaf: Some(b"verified leaf".to_vec()),
    };
    assert!(request.authorized_device(&cached).is_ok());
    let fresh = cached
        .clone()
        .with_fresh_directory(&temp.path().join("missing.json"));
    assert!(fresh.admit("local").is_ok());
    assert!(request.authorized_device(&fresh).is_err());
    assert!(cached.authorize(&id).is_err());
    let count: i64 = db
        .query_row("SELECT COUNT(*) FROM memberships", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
    assert!(fresh.admit("local").is_ok());

    // Profile/package handlers also have direct library entry points and must
    // not bypass admission by calling only the cached authorization predicate.
    db.execute("UPDATE directory_leases SET expires=unixepoch()+60", [])
        .unwrap();
    let profiles = rusty_tak::profile::Store::init(&temp.path().join("profiles.sqlite")).unwrap();
    assert_eq!(
        profiles
            .handle(&fresh, Some(b"verified leaf"), "GET", "/api/connection")
            .status,
        403
    );
    db.execute("UPDATE directory_leases SET expires=unixepoch()+60", [])
        .unwrap();
    let packages = rusty_tak::package::Store::init(&temp.path().join("packages.sqlite")).unwrap();
    assert_eq!(
        packages
            .handle(
                &fresh,
                Some(b"verified leaf"),
                "https://localhost",
                rusty_tak::package::Request {
                    method: "GET",
                    target: "/Marti/api/sync/search",
                    content_type: "",
                    content_length: 0,
                    body: &mut &b""[..],
                }
            )
            .status,
        403
    );
}

#[test]
fn expired_directory_lease_denies_admission_and_delivery_without_affecting_local_devices() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("store.sqlite");
    let store = Store::init(&path).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO devices VALUES ('a',1),('b',1); INSERT INTO channels VALUES ('blue'); INSERT INTO memberships VALUES ('blue','a',1,1),('blue','b',1,1); CREATE TABLE directory_leases(device TEXT PRIMARY KEY, dn TEXT, expires INTEGER, generation INTEGER); INSERT INTO directory_leases VALUES ('a','uid=a',unixepoch()+60,1);").unwrap();
    assert!(store.can_relay("a", "b").unwrap());
    db.execute("UPDATE directory_leases SET expires=unixepoch()-1", [])
        .unwrap();
    assert!(store.authorize("a").is_err());
    assert!(store.authorize("b").is_ok());
    assert!(!store.can_relay("a", "b").unwrap());
    assert!(!store.can_relay("b", "a").unwrap());
}

#[test]
fn failed_refresh_revokes_existing_grant_before_reading_config() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("store.sqlite");
    let store = Store::init(&path).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO devices VALUES ('a',1); INSERT INTO channels VALUES ('blue'); INSERT INTO memberships VALUES ('blue','a',1,1);").unwrap();
    let args = [
        "--store",
        path.to_str().unwrap(),
        "--config",
        "/nonexistent/rt28b.json",
        "--id",
        "a",
        "--dn",
        "uid=a",
        "--password-file",
        "/nonexistent/rt28b.pass",
    ]
    .map(str::to_owned);
    assert!(directory::command(&args).is_err());
    assert!(store.authorize("a").is_err());
    let count: i64 = db
        .query_row("SELECT COUNT(*) FROM memberships", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
    assert!(directory::command(&args).is_err());
    assert!(store.authorize("a").is_err());
}
