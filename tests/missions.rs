use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use rusty_tak::device;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    process::{Child, Command, Stdio},
    sync::Arc,
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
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
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let _cot = lines.next().unwrap().unwrap();
    let https = lines.next().unwrap().unwrap();
    (
        Server(child),
        https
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
        let config = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_client_auth_cert(
                vec![cert.der().clone()],
                PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )
            .unwrap();
        clients.push((id, Arc::new(config)));
        if index < 2 {
            rusty_tak::channel::command(
                &[
                    "create",
                    "--store",
                    path.join("devices").to_str().unwrap(),
                    "--name",
                    "alpha",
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
                    "alpha",
                    "--id",
                    &clients[index].0,
                    "--mode",
                    if index == 0 { "both" } else { "receive" },
                ]
                .map(String::from),
            )
            .unwrap();
        }
    }
    let mut roots = RootCertStore::empty();
    roots.add(ca.der().clone()).unwrap();
    clients.push((
        String::new(),
        Arc::new(
            ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        ),
    ));
    let (mut server, address) = start(path);
    let address = std::cell::Cell::new(address);
    let authorization = std::cell::RefCell::new(String::new());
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
            "{method} {target} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n{}\r\n",
            authorization.borrow()
        )
        .unwrap();
        let mut data = String::new();
        match stream.read_to_string(&mut data) {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => (),
            Err(e) => panic!("{e}"),
        }
        let (head, body) = data.split_once("\r\n\r\n").unwrap();
        (
            head.split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<u16>()
                .unwrap(),
            serde_json::from_str::<serde_json::Value>(body).unwrap_or_default(),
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
    // Kill/wait the actual compiled process and reopen its persisted database.
    server.0.kill().unwrap();
    server.0.wait().unwrap();
    let (restarted, new_address) = start(path);
    server = restarted;
    address.set(new_address);
    *authorization.borrow_mut() = format!("Authorization: Bearer {token}\r\n");
    let repeated = request(1, "PUT", "/Marti/api/missions/RT12/subscription");
    assert_eq!(repeated.0, 201);
    assert_eq!(repeated.1["data"]["token"], token);
    assert_eq!(
        repeated.1["data"]["createTime"],
        joined["data"]["createTime"]
    );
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
    assert_eq!(request(1, "GET", &format!("{root}/guid/{guid}")).0, 404);
    *authorization.borrow_mut() = format!("Authorization: Bearer {token}\r\n");
    assert_eq!(
        request(1, "PUT", "/Marti/api/missions/RT12/subscription").0,
        404
    );
    authorization.borrow_mut().clear();
    devices.disable(&clients[0].0).unwrap();
    assert_eq!(request(0, "GET", root).0, 403);
    drop(server);
}
