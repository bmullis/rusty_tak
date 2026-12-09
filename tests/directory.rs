use rusty_tak::{device::Store, directory};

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
