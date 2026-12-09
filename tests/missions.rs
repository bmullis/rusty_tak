use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use rusty_tak::{device, https, mission::Missions};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    sync::Arc,
};

#[test]
fn missions_over_verified_https_persist_and_enforce_current_policy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut p = CertificateParams::default();
    p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate().unwrap();
    let ca = p.self_signed(&key).unwrap();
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
    let missions = Missions::init(devices.clone()).unwrap();
    let mut clients = vec![];
    for (index, uid) in ["owner", "reader", "outsider"].iter().enumerate() {
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::default()
            .signed_by(&key, &issuer)
            .unwrap();
        let pem = path.join(format!("{uid}.pem"));
        fs::write(&pem, cert.pem()).unwrap();
        let id = devices.create(&pem).unwrap();
        missions.bind_uid(&id, uid).unwrap();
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
    let (listener, config) = https::bind(
        "127.0.0.1:0".parse().unwrap(),
        &path.join("server.pem"),
        &path.join("server.key"),
        &path.join("ca.pem"),
    )
    .unwrap();
    let address = listener.local_addr().unwrap();
    let database = path.join("devices");
    // Every request reopens both stores, proving no in-memory membership cache.
    std::thread::spawn(move || {
        https::serve(listener, config, move |request| {
            Missions::open(device::Store::open(&database).unwrap())
                .unwrap()
                .handle(request)
        })
        .unwrap()
    });
    let request = |client: usize, method: &str, target: &str| {
        let socket = TcpStream::connect(address).unwrap();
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
            "{method} {target} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n"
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
    let (status, body) = request(
        0,
        "PUT",
        "/Marti/api/missions/RT12?creatorUid=owner&group=alpha&description=Synthetic",
    );
    assert_eq!(status, 201);
    let guid = body["data"][0]["guid"].as_str().unwrap();
    assert_eq!(
        request(1, "GET", root).1["data"].as_array().unwrap().len(),
        1
    );
    for _ in 0..2 {
        assert_eq!(
            request(1, "PUT", "/Marti/api/missions/RT12/subscription?uid=reader").0,
            201
        );
    }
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
    devices.disable(&clients[0].0).unwrap();
    assert_eq!(request(0, "GET", root).0, 403);
}
