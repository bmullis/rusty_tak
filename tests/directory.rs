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

mod mock_ldaps {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::thread;
    use std::time::Duration;

    fn ber_tlv(tag: u8, val: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        let n = val.len();
        if n < 0x80 {
            out.push(n as u8);
        } else {
            let bytes = n.to_be_bytes();
            let first = bytes.iter().position(|&b| b != 0).unwrap();
            let slice = &bytes[first..];
            out.push(0x80 | slice.len() as u8);
            out.extend_from_slice(slice);
        }
        out.extend_from_slice(val);
        out
    }

    fn ber_int(v: i64) -> Vec<u8> {
        // Minimal positive integer encoding for small LDAP message IDs.
        if v < 0x80 {
            ber_tlv(0x02, &[v as u8])
        } else {
            ber_tlv(0x02, &[(v >> 8) as u8, (v & 0xff) as u8])
        }
    }

    fn read_tlv(stream: &mut impl Read) -> std::io::Result<(u8, Vec<u8>)> {
        let mut hdr = [0u8; 2];
        stream.read_exact(&mut hdr)?;
        let len = if hdr[1] < 0x80 {
            hdr[1] as usize
        } else {
            let n = (hdr[1] & 0x7f) as usize;
            let mut lbuf = vec![0u8; n];
            stream.read_exact(&mut lbuf)?;
            lbuf.iter().fold(0usize, |acc, &b| (acc << 8) | b as usize)
        };
        let mut body = vec![0u8; len];
        stream.read_exact(&mut body)?;
        Ok((hdr[0], body))
    }

    fn parse_tlv(data: &[u8], mut pos: usize) -> Option<(u8, &[u8], usize)> {
        let tag = *data.get(pos)?;
        pos += 1;
        let b1 = *data.get(pos)?;
        pos += 1;
        let len = if b1 < 0x80 {
            b1 as usize
        } else {
            let n = (b1 & 0x7f) as usize;
            let slice = data.get(pos..pos + n)?;
            pos += n;
            slice.iter().fold(0usize, |acc, &b| (acc << 8) | b as usize)
        };
        let val = data.get(pos..pos + len)?;
        Some((tag, val, pos + len))
    }

    fn ldap_msg(id: i64, op_tag: u8, op_body: &[u8]) -> Vec<u8> {
        let mut seq = ber_int(id);
        seq.extend_from_slice(&ber_tlv(op_tag, op_body));
        ber_tlv(0x30, &seq)
    }

    fn ldap_result_ok() -> Vec<u8> {
        let mut body = ber_tlv(0x0a, &[0]); // resultCode = success
        body.extend_from_slice(&ber_tlv(0x04, b"")); // matchedDN
        body.extend_from_slice(&ber_tlv(0x04, b"")); // diagnosticMessage
        body
    }

    fn search_entry(dn: &str, attrs: &[(&str, &[&[u8]])]) -> Vec<u8> {
        let mut partial_list = Vec::new();
        for (name, vals) in attrs {
            let mut set = Vec::new();
            for v in *vals {
                set.extend_from_slice(&ber_tlv(0x04, v));
            }
            let mut pa = ber_tlv(0x04, name.as_bytes());
            pa.extend_from_slice(&ber_tlv(0x31, &set));
            partial_list.extend_from_slice(&ber_tlv(0x30, &pa));
        }
        let mut entry = ber_tlv(0x04, dn.as_bytes());
        entry.extend_from_slice(&ber_tlv(0x30, &partial_list));
        entry
    }

    pub struct Server {
        pub addr: SocketAddr,
        pub ca_pem: String,
        pub locked: Arc<AtomicBool>,
        pub connections: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl Server {
        pub fn start() -> Self {
            let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
            let ca_pem = cert.cert.pem();
            let cert_der = CertificateDer::from(cert.cert.der().to_vec());
            let key_der =
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
            let tls_cfg = Arc::new(
                rustls::ServerConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
                    .with_safe_default_protocol_versions()
                    .unwrap()
                    .with_no_client_auth()
                    .with_single_cert(vec![cert_der], key_der)
                    .unwrap(),
            );
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            listener.set_nonblocking(true).unwrap();
            let locked = Arc::new(AtomicBool::new(false));
            let connections = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let (s_locked, s_conns, s_stop) = (locked.clone(), connections.clone(), stop.clone());
            let handle = thread::spawn(move || {
                while !s_stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((tcp, _)) => {
                            s_conns.fetch_add(1, Ordering::AcqRel);
                            let _ = tcp.set_nonblocking(false);
                            let _ = tcp.set_read_timeout(Some(Duration::from_secs(2)));
                            let tls_cfg = tls_cfg.clone();
                            let locked = s_locked.clone();
                            thread::spawn(move || {
                                let conn = rustls::ServerConnection::new(tls_cfg).unwrap();
                                let mut stream = rustls::StreamOwned::new(conn, tcp);
                                while let Ok((0x30, body)) = read_tlv(&mut stream) {
                                    let Some((0x02, id_bytes, p)) = parse_tlv(&body, 0) else {
                                        break;
                                    };
                                    let msg_id =
                                        id_bytes.iter().fold(0i64, |acc, &b| (acc << 8) | b as i64);
                                    let Some((op_tag, op_val, _)) = parse_tlv(&body, p) else {
                                        break;
                                    };
                                    match op_tag {
                                        0x60 => {
                                            // BindRequest -> BindResponse(success)
                                            let _ = stream.write_all(&ldap_msg(
                                                msg_id,
                                                0x61,
                                                &ldap_result_ok(),
                                            ));
                                            let _ = stream.flush();
                                        }
                                        0x63 => {
                                            // SearchRequest: inspect scope (0=Base -> user, 2=Subtree -> groups)
                                            let Some((_, base_bytes, p1)) = parse_tlv(op_val, 0)
                                            else {
                                                break;
                                            };
                                            let Some((_, scope_bytes, _)) = parse_tlv(op_val, p1)
                                            else {
                                                break;
                                            };
                                            let scope = scope_bytes.first().copied().unwrap_or(0);
                                            if scope == 0 {
                                                let dn =
                                                    std::str::from_utf8(base_bytes).unwrap_or("");
                                                let entry = if locked.load(Ordering::Acquire) {
                                                    search_entry(
                                                        dn,
                                                        &[(
                                                            "pwdAccountLockedTime",
                                                            &[b"000001010000Z"],
                                                        )],
                                                    )
                                                } else {
                                                    search_entry(dn, &[])
                                                };
                                                let _ = stream
                                                    .write_all(&ldap_msg(msg_id, 0x64, &entry));
                                            } else {
                                                let grp = search_entry(
                                                    "cn=blue,dc=example,dc=test",
                                                    &[("cn", &[b"blue"])],
                                                );
                                                let _ =
                                                    stream.write_all(&ldap_msg(msg_id, 0x64, &grp));
                                            }
                                            let _ = stream.write_all(&ldap_msg(
                                                msg_id,
                                                0x65,
                                                &ldap_result_ok(),
                                            ));
                                            let _ = stream.flush();
                                        }
                                        0x42 => break, // UnbindRequest
                                        _ => break,
                                    }
                                }
                            });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                addr,
                ca_pem,
                locked,
                connections,
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }
}

#[test]
fn periodic_refresh_watcher_revokes_directory_session_and_leaves_local_session_open() {
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let ldap = mock_ldaps::Server::start();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("store.sqlite");
    let ca_path = temp.path().join("ca.crt");
    let pass_path = temp.path().join("service.pass");
    let config_path = temp.path().join("dir.json");
    std::fs::write(&ca_path, &ldap.ca_pem).unwrap();
    std::fs::write(&pass_path, "reader-secret\n").unwrap();
    std::fs::write(
        &config_path,
        serde_json::json!({
            "url": format!("ldaps://{}", ldap.addr),
            "ca": ca_path.to_str().unwrap(),
            "service_dn": "uid=reader,dc=example,dc=test",
            "service_password_file": pass_path.to_str().unwrap(),
            "group_base": "dc=example,dc=test",
            "groups": {
                "cn=blue,dc=example,dc=test": {"channel": "blue", "mode": "both"}
            },
            "refresh_interval_secs": 1
        })
        .to_string(),
    )
    .unwrap();

    let cached = Store::init(&path).unwrap();
    let local_der = b"local-device-leaf";
    let local_id = rusty_tak::device::identity(local_der);
    let dir_der = b"directory-device-leaf";
    let dir_id = rusty_tak::device::identity(dir_der);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "INSERT INTO channels VALUES ('blue');
         CREATE TABLE directory_leases(device TEXT PRIMARY KEY, dn TEXT, expires INTEGER, generation INTEGER);",
    )
    .unwrap();
    db.execute("INSERT INTO devices VALUES (?1,1)", [&local_id])
        .unwrap();
    db.execute("INSERT INTO devices VALUES (?1,1)", [&dir_id])
        .unwrap();
    db.execute(
        "INSERT INTO directory_leases VALUES (?1,'uid=a,dc=example,dc=test',unixepoch()+60,1)",
        [&dir_id],
    )
    .unwrap();

    let fresh = cached.clone().with_fresh_directory(&config_path);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let mut local_client = TcpStream::connect(addr).unwrap();
    let (local_server, _) = listener.accept().unwrap();
    let _local_session = fresh.watch(local_der, &local_server).unwrap();

    let mut dir_client = TcpStream::connect(addr).unwrap();
    let (dir_server, _) = listener.accept().unwrap();
    let _dir_session = fresh.watch(dir_der, &dir_server).unwrap();
    let initial_conns = ldap.connections.load(Ordering::Acquire);
    assert!(initial_conns >= 1);

    // Wait past one 1-second periodic refresh tick while unlocked: session stays open
    // and the periodic watcher performs a live LDAPS recheck.
    std::thread::sleep(Duration::from_millis(1300));
    assert!(
        ldap.connections.load(Ordering::Acquire) > initial_conns,
        "periodic watcher should have rechecked LDAP"
    );
    dir_client
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let mut buf = [0u8; 8];
    assert!(matches!(
        dir_client.read(&mut buf),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock
            || e.kind() == std::io::ErrorKind::TimedOut
    ));

    // Lock the account natively via pwdAccountLockedTime: periodic watcher must revoke
    // the lease and close the directory-leased socket while leaving the local session open.
    ldap.locked.store(true, Ordering::Release);
    dir_client
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    let n = dir_client.read(&mut buf).unwrap();
    assert_eq!(n, 0, "directory-leased session must close on periodic lock");
    assert!(fresh.authorize(&dir_id).is_err());

    local_client
        .set_read_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    assert!(matches!(
        local_client.read(&mut buf),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock
            || e.kind() == std::io::ErrorKind::TimedOut
    ));
}

#[test]
fn invalid_refresh_interval_and_user_filter_fail_before_ldap_connection() {
    use std::sync::atomic::Ordering;

    let ldap = mock_ldaps::Server::start();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("store.sqlite");
    let ca_path = temp.path().join("ca.crt");
    let pass_path = temp.path().join("service.pass");
    let user_pass = temp.path().join("user.pass");
    let config_path = temp.path().join("dir.json");
    std::fs::write(&ca_path, &ldap.ca_pem).unwrap();
    std::fs::write(&pass_path, "reader-secret\n").unwrap();
    std::fs::write(&user_pass, "user-secret\n").unwrap();

    let cached = Store::init(&path).unwrap();
    let dir_id = rusty_tak::device::identity(b"dir-config-check");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "INSERT INTO channels VALUES ('blue');
         CREATE TABLE directory_leases(device TEXT PRIMARY KEY, dn TEXT, expires INTEGER, generation INTEGER);",
    )
    .unwrap();
    db.execute("INSERT INTO devices VALUES (?1,1)", [&dir_id])
        .unwrap();
    db.execute(
        "INSERT INTO directory_leases VALUES (?1,'uid=a,dc=example,dc=test',unixepoch()+60,1)",
        [&dir_id],
    )
    .unwrap();

    // Non-fresh (cached) mode does not contact LDAP or require directory config.
    assert!(cached.admit(&dir_id).is_ok());
    assert_eq!(ldap.connections.load(Ordering::Acquire), 0);

    let fresh = cached.with_fresh_directory(&config_path);
    for bad_patch in [
        serde_json::json!({"refresh_interval_secs": 0}),
        serde_json::json!({"refresh_interval_secs": 61}),
        serde_json::json!({"refresh_interval_secs": u64::MAX}),
        serde_json::json!({"user_filter": "   "}),
        serde_json::json!({"user_filter": "(&(objectClass=inetOrgPerson)"}),
    ] {
        db.execute(
            "UPDATE directory_leases SET expires=unixepoch()+60 WHERE device=?1",
            [&dir_id],
        )
        .unwrap();
        let mut cfg = serde_json::json!({
            "url": format!("ldaps://{}", ldap.addr),
            "ca": ca_path.to_str().unwrap(),
            "service_dn": "uid=reader,dc=example,dc=test",
            "service_password_file": pass_path.to_str().unwrap(),
            "group_base": "dc=example,dc=test",
            "groups": {
                "cn=blue,dc=example,dc=test": {"channel": "blue", "mode": "both"}
            }
        });
        for (k, v) in bad_patch.as_object().unwrap() {
            cfg[k] = v.clone();
        }
        std::fs::write(&config_path, cfg.to_string()).unwrap();

        assert!(
            fresh.admit(&dir_id).is_err(),
            "admit should reject {bad_patch}"
        );
        assert!(fresh.authorize(&dir_id).is_err());

        let args = [
            "--store",
            path.to_str().unwrap(),
            "--config",
            config_path.to_str().unwrap(),
            "--id",
            &dir_id,
            "--dn",
            "uid=a,dc=example,dc=test",
            "--password-file",
            user_pass.to_str().unwrap(),
        ]
        .map(str::to_owned);
        assert!(
            directory::command(&args).is_err(),
            "CLI directory command should reject {bad_patch}"
        );
        assert_eq!(
            ldap.connections.load(Ordering::Acquire),
            0,
            "invalid config {bad_patch} must fail before any LDAP TCP/TLS connection"
        );
    }
}
