use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rusqlite::{Connection, OpenFlags, types::Value as SqlValue};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use rusty_tak::{
    device,
    state_backup::{RestoreRequest, restore_with_store_hook},
};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
    thread,
    time::Duration,
};

#[derive(Debug, PartialEq)]
struct SqliteLogicalSnapshot {
    schema: Vec<(String, String, String, Option<String>)>,
    tables: Vec<(String, Vec<Vec<SqlValue>>)>,
}

fn sqlite_logical_snapshot(path: &Path) -> SqliteLogicalSnapshot {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    let mut schema_stmt = conn
        .prepare("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name")
        .unwrap();
    let schema = schema_stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();

    let mut tables_stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .unwrap();
    let table_names = tables_stmt
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();

    let mut tables = Vec::with_capacity(table_names.len());
    for table in table_names {
        let escaped = table.replace('"', "\"\"");
        let mut stmt = conn
            .prepare(&format!("SELECT * FROM \"{escaped}\""))
            .unwrap();
        let cols = stmt.column_count();
        let rows = stmt
            .query_map([], |r| {
                let mut row = Vec::with_capacity(cols);
                for idx in 0..cols {
                    row.push(r.get::<_, SqlValue>(idx)?);
                }
                Ok(row)
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        tables.push((table, rows));
    }
    SqliteLogicalSnapshot { schema, tables }
}

#[test]
fn interrupted_restore_child_helper() {
    let Ok(from) = std::env::var("RUSTY_TAK_TEST_MISSIONS_INTERRUPT_SRC") else {
        return;
    };
    let out = std::env::var("RUSTY_TAK_TEST_MISSIONS_INTERRUPT_DST").unwrap();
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

struct Server(
    Child,
    SocketAddr,
    Option<BufReader<std::process::ChildStdout>>,
);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        self.2.take();
    }
}
fn start(path: &std::path::Path) -> (Server, SocketAddr) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .current_dir(path)
        .args([
            "--bind",
            "127.0.0.1:0",
            "--cert",
            "server.pem",
            "--key",
            "server.key",
            "--client-ca",
            "ca.pem",
            "--device-store",
            "devices",
            "--https-bind",
            "127.0.0.1:0",
            "--enrollment-ca-key",
            "ca.key",
            "--missions",
            "enabled",
            "--profile-store",
            "profiles",
            "--package-store",
            "packages",
            "--package-origin",
            "https://localhost",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut cot = String::new();
    let mut https = String::new();
    output.read_line(&mut cot).unwrap();
    output.read_line(&mut https).unwrap();
    (
        Server(
            child,
            cot.trim()
                .strip_prefix("Listening on ")
                .unwrap()
                .parse()
                .unwrap(),
            Some(output),
        ),
        https
            .trim()
            .strip_prefix("HTTPS listening on ")
            .unwrap()
            .parse()
            .unwrap(),
    )
}
fn admin(path: &std::path::Path, args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .current_dir(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_capture_shape(actual: &serde_json::Value, case: &str) {
    let expected = include_str!("../docs/evidence/rt-12-reference-capture.txt")
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|v| v["case"] == case)
        .unwrap();
    fn compare(actual: &serde_json::Value, expected: &serde_json::Value) {
        use serde_json::Value;
        match (actual, expected) {
            (Value::Object(a), Value::Object(e)) => {
                assert_eq!(a.keys().collect::<Vec<_>>(), e.keys().collect::<Vec<_>>());
                for (key, value) in e {
                    compare(&a[key], value);
                }
            }
            (Value::Array(a), Value::Array(e)) => {
                assert_eq!(a.len(), e.len());
                for (a, e) in a.iter().zip(e) {
                    compare(a, e);
                }
            }
            (Value::String(_), Value::String(_))
            | (Value::Number(_), Value::Number(_))
            | (Value::Bool(_), Value::Bool(_))
            | (Value::Null, Value::Null) => (),
            _ => panic!("response field type differs: {actual:?} versus {expected:?}"),
        }
    }
    compare(actual, &expected["body"]);
}

#[test]
fn missions_over_verified_https_persist_and_enforce_current_policy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut p = CertificateParams::default();
    p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    p.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
    let key = KeyPair::generate().unwrap();
    let ca = p.self_signed(&key).unwrap();
    fs::write(path.join("ca.key"), key.serialize_pem()).unwrap();
    let issuer = Issuer::new(p, key);
    let key = KeyPair::generate().unwrap();
    let server = CertificateParams::new(vec!["localhost".into()])
        .unwrap()
        .signed_by(&key, &issuer)
        .unwrap();
    fs::write(path.join("server.pem"), server.pem()).unwrap();
    fs::write(path.join("server.key"), key.serialize_pem()).unwrap();
    fs::write(path.join("ca.pem"), ca.pem()).unwrap();
    let devices = device::Store::init(&path.join("devices")).unwrap();
    fs::write(
        path.join("secret"),
        device::identity(&KeyPair::generate().unwrap().serialize_der()),
    )
    .unwrap();
    admin(
        path,
        &[
            "enrollment",
            "grant",
            "--store",
            "devices",
            "--name",
            "fixture",
            "--uid",
            "fixture",
            "--secret-file",
            "secret",
        ],
    );
    admin(path, &["mission", "init", "--store", "devices"]);
    rusty_tak::package::Store::init(&path.join("packages")).unwrap();
    let profiles = rusty_tak::profile::Store::init(&path.join("profiles")).unwrap();
    let mut clients = vec![];
    for (index, uid) in ["owner", "reader", "outsider"].iter().enumerate() {
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::default()
            .signed_by(&key, &issuer)
            .unwrap();
        let pem = path.join(format!("{uid}.pem"));
        fs::write(&pem, cert.pem()).unwrap();
        let id = devices.create(&pem).unwrap();
        admin(
            path,
            &[
                "mission",
                "bind",
                "--store",
                "devices",
                "--id",
                &id,
                "--uid",
                uid,
                "--username",
                uid,
            ],
        );
        let mut roots = RootCertStore::empty();
        roots.add(ca.der().clone()).unwrap();
        let config = ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_client_auth_cert(
                vec![cert.der().clone()],
                PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )
            .unwrap();
        clients.push((id, Arc::new(config)));
        let channel = if index < 2 { "alpha" } else { "outside" };
        rusty_tak::channel::command(
            &[
                "create",
                "--store",
                path.join("devices").to_str().unwrap(),
                "--name",
                channel,
            ]
            .map(String::from),
        )
        .unwrap();
        rusty_tak::channel::command(
            &[
                "set",
                "--store",
                path.join("devices").to_str().unwrap(),
                "--name",
                channel,
                "--id",
                &clients[index].0,
                "--mode",
                if index == 1 { "receive" } else { "both" },
            ]
            .map(String::from),
        )
        .unwrap();
    }
    let profile_archive = include_bytes!("fixtures/profile-alpha.zip");
    profiles
        .assign(&devices, &clients[1].0, "restore-fixture", profile_archive)
        .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(ca.der().clone()).unwrap();
    clients.push((
        String::new(),
        Arc::new(
            ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        ),
    ));
    let (mut server, address) = start(path);
    let address = std::cell::Cell::new(address);
    let authorization = std::cell::RefCell::new(String::new());
    let request_body = std::cell::RefCell::new(Vec::<u8>::new());
    let content_type = std::cell::RefCell::new(String::from("application/json"));
    let response_body = std::cell::RefCell::new(Vec::<u8>::new());
    let response_headers = std::cell::RefCell::new(String::new());
    let request = |client: usize, method: &str, target: &str| {
        let socket = TcpStream::connect(address.get()).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut stream = StreamOwned::new(
            ClientConnection::new(
                clients[client].1.clone(),
                ServerName::try_from("localhost").unwrap(),
            )
            .unwrap(),
            socket,
        );
        write!(
            stream,
            "{method} {target} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nContent-Type: {}\r\n{}\r\n",
            request_body.borrow().len(),
            content_type.borrow(),
            authorization.borrow()
        )
        .unwrap();
        stream.write_all(&request_body.borrow()).unwrap();
        let mut data = Vec::new();
        match stream.read_to_end(&mut data) {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => (),
            Err(e) => panic!("{e}"),
        }
        let split = data.windows(4).position(|b| b == b"\r\n\r\n").unwrap();
        let head = std::str::from_utf8(&data[..split]).unwrap();
        *response_headers.borrow_mut() = head.to_owned();
        let body = &data[split + 4..];
        *response_body.borrow_mut() = body.to_vec();
        (
            head.split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<u16>()
                .unwrap(),
            serde_json::from_slice::<serde_json::Value>(body).unwrap_or_default(),
        )
    };
    let root = "/Marti/api/missions";
    assert_eq!(request(3, "GET", root).0, 401);
    assert_eq!(
        request(
            0,
            "PUT",
            "/Marti/api/missions/Wrong?creatorUid=reader&group=alpha"
        )
        .0,
        403
    );
    let (status, body) = request(
        0,
        "PUT",
        "/Marti/api/missions/RT12?creatorUid=owner&group=alpha&description=Synthetic",
    );
    assert_eq!(status, 201);
    assert_capture_shape(&body, "create");
    assert_eq!(request(3, "GET", "/Marti/api/missions/RT12").0, 401);
    assert_eq!(
        request(
            0,
            "PUT",
            "/Marti/api/missions/RT12?creatorUid=owner&group=alpha"
        )
        .0,
        409
    );
    assert!(body["data"][0]["token"].is_string());
    assert_eq!(body["data"][0]["ownerRole"]["type"], "MISSION_OWNER");
    let guid = body["data"][0]["guid"].as_str().unwrap();
    assert_eq!(
        request(1, "GET", root).1["data"].as_array().unwrap().len(),
        1
    );
    assert_capture_shape(&request(1, "GET", root).1, "discover");
    for _ in 0..2 {
        assert_eq!(
            request(1, "PUT", "/Marti/api/missions/RT12/subscription?uid=reader").0,
            201
        );
    }
    let joined = request(1, "PUT", "/Marti/api/missions/RT12/subscription?uid=reader").1;
    assert_capture_shape(&joined, "join");
    let token = joined["data"]["token"].as_str().unwrap().to_owned();
    assert_eq!(joined["data"]["username"], "reader");
    assert!(
        joined["data"]["createTime"]
            .as_str()
            .unwrap()
            .ends_with("GMT")
    );
    // Simulate the exact RT-12 schema on disk, then upgrade twice without
    // replacing any mission, identity, subscription, or persisted token.
    server.0.kill().unwrap();
    server.0.wait().unwrap();
    let legacy = rusqlite::Connection::open(path.join("devices")).unwrap();
    let legacy_metadata: String = legacy
        .query_row("SELECT metadata FROM missions WHERE name='RT12'", [], |r| {
            r.get(0)
        })
        .unwrap();
    legacy
        .execute_batch(
            "DROP TABLE mission_changes; DROP TABLE mission_items; DROP TABLE mission_events; DROP TABLE mission_sync_schema;",
        )
        .unwrap();
    admin(path, &["mission", "init", "--store", "devices"]);
    admin(path, &["mission", "init", "--store", "devices"]);
    assert_eq!(
        legacy
            .query_row("SELECT metadata FROM missions WHERE name='RT12'", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        legacy_metadata
    );
    let (upgraded, new_address) = start(path);
    server = upgraded;
    address.set(new_address);
    let before = request(1, "GET", "/Marti/api/missions/RT12/changes").1;
    assert_eq!(before["data"].as_array().unwrap().len(), 1);
    let cursor = before["cursor"].as_i64().unwrap();
    // Every request closes the TLS socket. The reader remains disconnected
    // throughout mutations; no memory-local delivery queue can satisfy replay.
    let archive = include_bytes!("fixtures/rt11.zip");
    let hash = device::identity(archive);
    *content_type.borrow_mut() = "multipart/form-data; boundary=rt13".into();
    let mut upload = b"--rt13\r\nContent-Disposition: form-data; name=\"assetfile\"; filename=\"rt13.zip\"\r\nContent-Type: application/zip\r\n\r\n".to_vec();
    upload.extend_from_slice(archive);
    upload.extend_from_slice(b"\r\n--rt13--\r\n");
    *request_body.borrow_mut() = upload;
    assert_eq!(
        request(
            0,
            "POST",
            "/Marti/sync/missionupload?channel=alpha&creatorUid=owner"
        )
        .0,
        200
    );
    *content_type.borrow_mut() = "application/json".into();
    let add = serde_json::json!({"hashes":[hash]})
        .to_string()
        .into_bytes();
    *request_body.borrow_mut() = add.clone();
    assert_eq!(
        request(
            1,
            "PUT",
            "/Marti/api/missions/RT12/contents?creatorUid=reader"
        )
        .0,
        403
    );
    assert_eq!(
        request(
            2,
            "PUT",
            "/Marti/api/missions/RT12/contents?creatorUid=outsider"
        )
        .0,
        404
    );
    assert_eq!(
        request(
            0,
            "PUT",
            "/Marti/api/missions/RT12/contents?creatorUid=reader"
        )
        .0,
        403
    );
    for _ in 0..2 {
        assert_eq!(
            request(
                0,
                "PUT",
                "/Marti/api/missions/RT12/contents?creatorUid=owner"
            )
            .0,
            200
        );
    }
    let event_fixtures: Vec<serde_json::Value> =
        include_str!("../docs/evidence/rt-13-reference-capture.txt")
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter(|v| v["case"] == "synthetic-event")
            .collect();
    assert_eq!(event_fixtures.len(), 2);
    let send_events = |client: usize, events: Vec<String>, expected: i64| {
        let socket = TcpStream::connect(server.1).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut stream = StreamOwned::new(
            ClientConnection::new(
                clients[client].1.clone(),
                ServerName::try_from("localhost").unwrap(),
            )
            .unwrap(),
            socket,
        );
        for xml in events {
            stream.write_all(xml.as_bytes()).unwrap();
        }
        stream.flush().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let count: i64 = legacy
                .query_row(
                    "SELECT count(*) FROM mission_events WHERE identity=?1",
                    [&clients[client].0],
                    |r| r.get(0),
                )
                .unwrap();
            if count == expected {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "compiled server did not snapshot both events"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    send_events(
        0,
        event_fixtures
            .iter()
            .map(|v| v["xml"].as_str().unwrap().to_owned())
            .collect(),
        2,
    );
    // Claimed UIDs do not let another certificate replace the owner's events.
    send_events(
        2,
        event_fixtures
            .iter()
            .map(|v| {
                v["xml"]
                    .as_str()
                    .unwrap()
                    .replace("callsign=\"rt13-", "callsign=\"spoof-")
            })
            .collect(),
        2,
    );
    request_body.borrow_mut().clear();
    assert_eq!(request(1, "GET", "/Marti/api/cot/xml/rt13-keep").0, 404);
    *request_body.borrow_mut() = serde_json::json!({"uids":["rt13-keep","rt13-remove"]})
        .to_string()
        .into_bytes();
    assert_eq!(
        request(
            0,
            "PUT",
            "/Marti/api/missions/RT12/contents?creatorUid=owner"
        )
        .0,
        200
    );
    request_body.borrow_mut().clear();
    let native_item = "/Marti/api/cot/xml/rt13-keep";
    assert_eq!(request(1, "GET", native_item).0, 200);
    assert_eq!(
        response_body.borrow().as_slice(),
        event_fixtures[0]["xml"].as_str().unwrap().as_bytes()
    );
    assert!(
        response_headers
            .borrow()
            .contains("Content-Type: application/xml")
    );
    assert_eq!(request(3, "GET", native_item).0, 401);
    assert_eq!(request(2, "GET", native_item).0, 404);
    assert_eq!(request(1, "GET", "/Marti/api/cot/xml/unknown").0, 404);
    *authorization.borrow_mut() = "Authorization: Bearer invalid\r\n".into();
    assert_eq!(request(1, "GET", native_item).0, 401);
    *authorization.borrow_mut() = format!("Authorization: Bearer {token}\r\n");
    assert_eq!(request(1, "GET", native_item).0, 200);
    assert_eq!(request(0, "GET", native_item).0, 401);
    authorization.borrow_mut().clear();

    let special_xml = |uid: &str| {
        event_fixtures[0]["xml"]
            .as_str()
            .unwrap()
            .replace("uid=\"rt13-keep\"", &format!("uid=\"{uid}\""))
    };
    let plus = special_xml("native+item");
    let slash = special_xml("native/item");
    let percent = special_xml("native%2Fitem");
    let space = special_xml("native item");
    send_events(
        0,
        vec![plus.clone(), slash.clone(), percent.clone(), space.clone()],
        6,
    );
    let mut reader_tokens = Vec::new();
    for mission in ["NativeA", "NativeB"] {
        let path = format!("{root}/{mission}");
        assert_eq!(
            request(0, "PUT", &format!("{path}?creatorUid=owner&group=alpha")).0,
            201
        );
        let (status, joined) = request(1, "PUT", &format!("{path}/subscription?uid=reader"));
        assert_eq!(status, 201);
        reader_tokens.push(joined["data"]["token"].as_str().unwrap().to_owned());
        *request_body.borrow_mut() =
            serde_json::json!({"uids":["native+item","native/item","native%2Fitem","native item"]})
                .to_string()
                .into_bytes();
        assert_eq!(
            request(0, "PUT", &format!("{path}/contents?creatorUid=owner")).0,
            200
        );
        request_body.borrow_mut().clear();
    }
    // Identical visible snapshots are safe without a mission token. Each
    // encoded segment resolves once to its original UID and never aliases a peer.
    let item_root = "/Marti/api/cot/xml";
    for (segment, xml) in [
        ("native+item", &plus),
        ("native%2Bitem", &plus),
        ("native%2Fitem", &slash),
        ("native%252Fitem", &percent),
        ("native%20item", &space),
    ] {
        assert_eq!(request(1, "GET", &format!("{item_root}/{segment}")).0, 200);
        assert_eq!(response_body.borrow().as_slice(), xml.as_bytes());
    }
    assert_eq!(
        request(1, "GET", &format!("{item_root}/native/item")).0,
        400
    );
    assert_eq!(
        request(1, "GET", &format!("{item_root}/native%+2item")).0,
        400
    );

    let revised = plus.replace("callsign=\"rt13-", "callsign=\"revised-");
    assert_ne!(plus, revised);
    // The extra UID confirms the preceding update reached staging before attachment.
    send_events(0, vec![revised.clone(), special_xml("native-ready")], 7);
    *request_body.borrow_mut() = serde_json::json!({"uids":["native+item"]})
        .to_string()
        .into_bytes();
    assert_eq!(
        request(
            0,
            "PUT",
            &format!("{root}/NativeB/contents?creatorUid=owner")
        )
        .0,
        200
    );
    request_body.borrow_mut().clear();
    let duplicate = format!("{item_root}/native+item");
    assert_eq!(request(1, "GET", &duplicate).0, 409);
    assert!(response_body.borrow().is_empty());
    for (mission_token, xml) in reader_tokens.iter().zip([&plus, &revised]) {
        *authorization.borrow_mut() = format!("Authorization: Bearer {mission_token}\r\n");
        assert_eq!(request(1, "GET", &duplicate).0, 200);
        assert_eq!(response_body.borrow().as_slice(), xml.as_bytes());
        assert_eq!(request(2, "GET", &duplicate).0, 404);
    }
    authorization.borrow_mut().clear();
    assert_eq!(
        request(
            0,
            "DELETE",
            &format!("{root}/NativeB/contents?creatorUid=owner&uid=native%2Bitem")
        )
        .0,
        200
    );
    assert_eq!(request(1, "GET", &duplicate).0, 200);
    assert_eq!(response_body.borrow().as_slice(), plus.as_bytes());
    *authorization.borrow_mut() = format!("Authorization: Bearer {}\r\n", reader_tokens[1]);
    assert_eq!(request(1, "GET", &duplicate).0, 401);
    authorization.borrow_mut().clear();
    for mission in ["NativeA", "NativeB"] {
        assert_eq!(
            request(1, "DELETE", &format!("{root}/{mission}/subscription")).0,
            200
        );
    }

    *request_body.borrow_mut() = serde_json::json!({"uids":["rt13-keep","rt13-remove"]})
        .to_string()
        .into_bytes();
    // Retry the same UID update too; it must not create additional changes.
    assert_eq!(
        request(
            0,
            "PUT",
            "/Marti/api/missions/RT12/contents?creatorUid=owner"
        )
        .0,
        200
    );
    // A failed multi-item request rolls back its earlier valid item.
    *request_body.borrow_mut() = serde_json::json!({"uids":["must-rollback",""]})
        .to_string()
        .into_bytes();
    assert_eq!(
        request(
            0,
            "PUT",
            "/Marti/api/missions/RT12/contents?creatorUid=owner"
        )
        .0,
        400
    );
    request_body.borrow_mut().clear();
    for _ in 0..2 {
        assert_eq!(
            request(
                0,
                "DELETE",
                "/Marti/api/missions/RT12/contents?creatorUid=owner&uid=rt13-remove"
            )
            .0,
            200
        );
    }
    assert_eq!(
        request(
            0,
            "DELETE",
            &format!("/Marti/api/missions/RT12/contents?creatorUid=owner&hash={hash}")
        )
        .0,
        200
    );
    *request_body.borrow_mut() = add;
    assert_eq!(
        request(
            0,
            "PUT",
            "/Marti/api/missions/RT12/contents?creatorUid=owner"
        )
        .0,
        200
    );
    request_body.borrow_mut().clear();
    assert_eq!(request(1, "GET", "/Marti/api/cot/xml/rt13-remove").0, 404);
    // RT-17: capture client-visible state before quiescing every writer.
    let saved_mission = request(1, "GET", "/Marti/api/missions/RT12").1;
    let saved_changes = request(1, "GET", "/Marti/api/missions/RT12/changes").1;
    assert_eq!(request(1, "GET", "/api/connection").0, 200);
    assert_eq!(&*response_body.borrow(), profile_archive);
    assert_eq!(
        request(1, "GET", &format!("/Marti/sync/content?hash={hash}")).0,
        200
    );
    assert_eq!(device::identity(&response_body.borrow()), hash);
    // An otherwise authorized certificate proves disabled policy survives restore.
    devices.disable(&clients[0].0).unwrap();
    assert_eq!(request(0, "GET", native_item).0, 403);
    assert_eq!(request(0, "GET", root).0, 403);
    assert_eq!(request(0, "GET", "/api/connection").0, 403);
    assert_eq!(
        request(0, "GET", &format!("/Marti/sync/content?hash={hash}")).0,
        403
    );
    server.0.kill().unwrap();
    server.0.wait().unwrap();
    drop(legacy);
    let backup = path.join("backup");
    let restored = path.join("restored");
    let output = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .current_dir(path)
        .args([
            "state",
            "backup",
            "--writers-stopped",
            "--devices",
            "devices",
            "--packages",
            "packages",
            "--profiles",
            "profiles",
            "--out",
        ])
        .arg(&backup)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let originals: Vec<_> = ["devices", "packages", "profiles"]
        .into_iter()
        .map(|name| (name, fs::read(path.join(name)).unwrap()))
        .collect();
    let partial = path.join("interrupted");
    let mut interrupted = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "interrupted_restore_child_helper", "--nocapture"])
        .env("RUSTY_TAK_TEST_MISSIONS_INTERRUPT_SRC", &backup)
        .env("RUSTY_TAK_TEST_MISSIONS_INTERRUPT_DST", &partial)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(interrupted.stdout.take().unwrap());
    let mut saw_progress = false;
    let mut progress = String::new();
    while reader.read_line(&mut progress).unwrap() > 0 {
        if progress.trim() == "first store copied" {
            saw_progress = true;
            break;
        }
        progress.clear();
    }
    assert!(saw_progress, "interrupted child never emitted progress");
    interrupted.kill().unwrap();
    interrupted.wait().unwrap();
    assert!(!partial.join("COMPLETE").exists());
    for (name, bytes) in originals {
        assert_eq!(fs::read(path.join(name)).unwrap(), bytes);
    }
    let output = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .args(["state", "restore", "--writers-stopped", "--from"])
        .arg(&backup)
        .arg("--out")
        .arg(&restored)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // Compare every persisted table, including enrollment scopes, membership,
    // mission identities/tokens/events/history, and both archive BLOB stores.
    for name in ["devices", "packages", "profiles"] {
        assert_eq!(
            sqlite_logical_snapshot(&path.join(name)),
            sqlite_logical_snapshot(&restored.join(name)),
            "logical SQLite mismatch for {name}"
        );
    }
    // Key material is provisioned separately, never included in state snapshots.
    for name in ["ca.pem", "ca.key", "server.pem", "server.key"] {
        fs::copy(path.join(name), restored.join(name)).unwrap();
    }
    // The previous working dataset is still independently bootable.
    let (previous, previous_address) = start(path);
    address.set(previous_address);
    assert_eq!(
        request(1, "GET", "/Marti/api/missions/RT12").1,
        saved_mission
    );
    assert_eq!(request(0, "GET", native_item).0, 403);
    assert_eq!(request(0, "GET", root).0, 403);
    drop(previous);
    let path = restored.as_path();
    let devices = device::Store::open(&path.join("devices")).unwrap();
    let (restarted, new_address) = start(path);
    server = restarted;
    address.set(new_address);
    assert_eq!(
        request(1, "GET", "/Marti/api/missions/RT12").1,
        saved_mission
    );
    assert_eq!(
        request(1, "GET", "/Marti/api/missions/RT12/changes").1,
        saved_changes
    );
    assert_eq!(request(1, "GET", "/api/connection").0, 200);
    assert_eq!(&*response_body.borrow(), profile_archive);
    assert_eq!(request(0, "GET", native_item).0, 403);
    assert_eq!(request(0, "GET", root).0, 403);
    assert_eq!(request(0, "GET", "/api/connection").0, 403);
    assert_eq!(
        request(0, "GET", &format!("/Marti/sync/content?hash={hash}")).0,
        403
    );
    // Re-enable only in the restored fixture to continue the RT-13 regression.
    let db = rusqlite::Connection::open(path.join("devices")).unwrap();
    db.execute("UPDATE devices SET enabled=1 WHERE id=?1", [&clients[0].0])
        .unwrap();
    *authorization.borrow_mut() = format!("Authorization: Bearer {token}\r\n");
    let repeated = request(1, "PUT", "/Marti/api/missions/RT12/subscription");
    assert_eq!(repeated.0, 201);
    assert_eq!(repeated.1["data"]["token"], token);
    assert_eq!(
        repeated.1["data"]["createTime"],
        joined["data"]["createTime"]
    );
    let resumed = request(
        1,
        "GET",
        &format!("/Marti/api/missions/RT12/changes?after={cursor}"),
    );
    assert_eq!(resumed.0, 200);
    let changes = resumed.1["data"].as_array().unwrap();
    assert_eq!(changes.len(), 6);
    assert_eq!(
        changes
            .iter()
            .map(|c| c["type"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "ADD_CONTENT",
            "ADD_CONTENT",
            "ADD_CONTENT",
            "REMOVE_CONTENT",
            "REMOVE_CONTENT",
            "ADD_CONTENT"
        ]
    );
    let last = resumed.1["cursor"].as_i64().unwrap();
    let all_history = request(1, "GET", "/Marti/api/missions/RT12/changes");
    assert_eq!(all_history.0, 200);
    for hint in [
        "25",
        "0",
        "-1",
        "abc",
        "1.5",
        "",
        "9999999999999999999999999999",
    ] {
        assert_eq!(
            request(
                1,
                "GET",
                &format!("/Marti/api/missions/RT12/changes?squashed=false&secago={hint}")
            ),
            all_history
        );
    }
    assert_eq!(
        request(
            1,
            "GET",
            &format!("/Marti/api/missions/RT12/changes?after={cursor}&secago=25")
        ),
        resumed
    );
    assert_eq!(
        request(
            1,
            "GET",
            &format!("/Marti/api/missions/RT12/changes?after={last}")
        )
        .1["data"],
        serde_json::json!([])
    );
    assert_eq!(
        request(
            1,
            "GET",
            &format!("/Marti/api/missions/RT12/changes?after={}", last + 1)
        )
        .0,
        400
    );
    // Applying missed deltas reconstructs the reference final UID and digest sets.
    let mut hashes = std::collections::BTreeSet::new();
    let mut uids = std::collections::BTreeSet::new();
    for change in changes {
        let (set, key) = if change.get("contentResource").is_some() {
            (
                &mut hashes,
                change["contentResource"]["hash"].as_str().unwrap(),
            )
        } else {
            (&mut uids, change["missionGuid"].as_str().unwrap())
        };
        if change["type"] == "ADD_CONTENT" {
            set.insert(key.to_owned());
        } else {
            set.remove(key);
        }
    }
    let captured: serde_json::Value = include_str!("../docs/evidence/rt-13-reference-capture.txt")
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|v| v["case"] == "reconnect-state")
        .unwrap();
    let expected = &captured["body"]["data"][0];
    assert_eq!(
        hashes,
        expected["contents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["data"]["hash"].as_str().unwrap().to_owned())
            .collect()
    );
    assert_eq!(
        uids,
        expected["uids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["data"].as_str().unwrap().to_owned())
            .collect()
    );
    let snapshot = request(1, "GET", "/Marti/api/missions/RT12").1;
    assert_eq!(snapshot["data"][0]["contents"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["data"][0]["uids"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["data"][0]["uids"][0]["data"], "rt13-keep");
    for field in ["hash", "name", "size", "mimeType", "keywords", "expiration"] {
        assert_eq!(
            snapshot["data"][0]["contents"][0]["data"][field],
            expected["contents"][0]["data"][field],
            "resource field {field}"
        );
    }
    assert_eq!(
        snapshot["data"][0]["uids"][0]["details"],
        expected["uids"][0]["details"]
    );
    assert_eq!(request(1, "GET", "/Marti/api/missions/RT12/cot").0, 200);
    let xml = String::from_utf8(response_body.borrow().clone()).unwrap();
    let expected_xml = event_fixtures
        .iter()
        .find(|v| v["uid"] == "rt13-keep")
        .unwrap()["xml"]
        .as_str()
        .unwrap();
    assert_eq!(xml, format!("<events>{expected_xml}</events>"));
    assert_eq!(
        request(1, "GET", &format!("/Marti/sync/content?hash={hash}")).0,
        200
    );
    assert_eq!(device::identity(&response_body.borrow()), hash);
    assert_eq!(
        request(
            1,
            "DELETE",
            "/Marti/api/missions/RT12/subscription?uid=owner"
        )
        .0,
        403
    );
    assert_eq!(
        request(1, "DELETE", "/Marti/api/missions/RT12/subscription").0,
        200
    );
    server.0.kill().unwrap();
    server.0.wait().unwrap();
    let (after_unsubscribe, new_address) = start(path);
    server = after_unsubscribe;
    address.set(new_address);
    assert_eq!(request(1, "GET", "/Marti/api/missions/RT12/changes").0, 401);
    authorization.borrow_mut().clear();
    assert_eq!(request(1, "GET", "/Marti/api/missions/RT12/changes").0, 404);
    assert_eq!(request(1, "GET", "/Marti/api/missions/RT12/cot").0, 404);
    assert_eq!(request(1, "GET", native_item).0, 404);
    assert_eq!(
        request(1, "GET", &format!("/Marti/sync/content?hash={hash}")).0,
        404
    );
    assert_eq!(
        request(1, "HEAD", &format!("/Marti/sync/content?hash={hash}")).0,
        404
    );
    assert_eq!(
        request(1, "GET", &format!("/Marti/api/sync/search?hash={hash}")).1["data"],
        serde_json::json!([])
    );
    assert_eq!(
        request(1, "GET", "/Marti/api/missions/RT12").1["data"][0]["contents"],
        serde_json::json!([])
    );
    assert_eq!(
        request(1, "GET", "/Marti/sync/search?keywords=missionpackage").1,
        serde_json::json!({"resultCount":0,"results":[]})
    );
    let rejoined = request(1, "PUT", "/Marti/api/missions/RT12/subscription?uid=reader");
    assert_eq!(rejoined.0, 201);
    assert_ne!(rejoined.1["data"]["token"], token);
    assert_eq!(
        rejoined.1["data"]["mission"]["contents"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // Retired tokens never become valid again after a new subscription.
    *authorization.borrow_mut() = format!("Authorization: Bearer {token}\r\n");
    // An otherwise authorized owner cannot replay the other certificate's token.
    assert_eq!(request(0, "GET", &format!("{root}/guid/{guid}")).0, 401);
    authorization.borrow_mut().clear();
    assert_eq!(
        request(1, "GET", &format!("{root}/guid/{guid}")).1["data"][0]["description"],
        "Synthetic"
    );
    assert_eq!(request(2, "GET", root).1["data"], serde_json::json!([]));
    for (method, target) in [
        ("GET", format!("{root}/RT12")),
        ("GET", format!("{root}/guid/{guid}")),
        (
            "GET",
            format!("{root}/RT12/changes?squashed=false&secago=25"),
        ),
        ("PUT", format!("{root}/RT12/subscription?uid=outsider")),
    ] {
        assert_eq!(request(2, method, &target).0, 404);
    }
    assert_eq!(
        request(1, "PUT", "/Marti/api/missions/RT12/subscription?uid=owner").0,
        403
    );
    let db = rusqlite::Connection::open(path.join("devices")).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM mission_subscriptions WHERE identity=?1",
            [&clients[1].0],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
    db.execute("DELETE FROM memberships WHERE device=?1", [&clients[1].0])
        .unwrap();
    assert_eq!(request(1, "GET", native_item).0, 404);
    assert_eq!(request(1, "GET", &format!("{root}/guid/{guid}")).0, 404);
    assert_eq!(request(1, "GET", "/Marti/api/missions/RT12/changes").0, 404);
    assert_eq!(
        request(1, "GET", &format!("/Marti/sync/content?hash={hash}")).0,
        404
    );
    *authorization.borrow_mut() = format!("Authorization: Bearer {token}\r\n");
    assert_eq!(
        request(1, "PUT", "/Marti/api/missions/RT12/subscription").0,
        404
    );
    authorization.borrow_mut().clear();
    // A missing synchronization table must never turn a protected package back
    // into an ordinary channel-only download.
    db.execute_batch("ALTER TABLE mission_items RENAME TO broken_mission_items;")
        .unwrap();
    assert_eq!(
        request(0, "GET", &format!("/Marti/sync/content?hash={hash}")).0,
        503
    );
    db.execute_batch("ALTER TABLE broken_mission_items RENAME TO mission_items;")
        .unwrap();
    devices.disable(&clients[0].0).unwrap();
    assert_eq!(request(0, "GET", "/Marti/api/missions/RT12/cot").0, 403);
    assert_eq!(request(0, "GET", native_item).0, 403);
    assert_eq!(request(0, "GET", root).0, 403);
    assert_eq!(request(0, "GET", "/Marti/api/missions/RT12/changes").0, 403);
    assert_eq!(
        request(0, "GET", &format!("/Marti/sync/content?hash={hash}")).0,
        403
    );
    drop(server);
}
