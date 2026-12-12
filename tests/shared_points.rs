//! RT-28j: single-channel shared points through the CoT listener.
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, KeyUsagePurpose,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use rusty_tak::{
    device,
    shared_point::{Points, Refusal},
};
use serde_json::json;
use std::{
    fs,
    io::Read,
    net::TcpStream,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Client = StreamOwned<ClientConnection, TcpStream>;

struct Fixture {
    dir: tempfile::TempDir,
    root: Certificate,
    issuer: Issuer<'static, KeyPair>,
    store: device::Store,
}

fn leaf(issuer: &Issuer<'_, KeyPair>, server: bool) -> (Certificate, KeyPair) {
    let mut params = CertificateParams::new(vec!["localhost".into()]).unwrap();
    params.extended_key_usages = vec![if server {
        ExtendedKeyUsagePurpose::ServerAuth
    } else {
        ExtendedKeyUsagePurpose::ClientAuth
    }];
    let key = KeyPair::generate().unwrap();
    (params.signed_by(&key, issuer).unwrap(), key)
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let key = KeyPair::generate().unwrap();
        let root = params.self_signed(&key).unwrap();
        let issuer = Issuer::new(params, key);
        let (cert, key) = leaf(&issuer, true);
        fs::write(dir.path().join("server.pem"), cert.pem()).unwrap();
        fs::write(dir.path().join("key.pem"), key.serialize_pem()).unwrap();
        fs::write(dir.path().join("ca.pem"), root.pem()).unwrap();
        let store = device::Store::init(&dir.path().join("devices.db")).unwrap();
        for channel in ["ops", "other"] {
            rusty_tak::channel::command(&args(&dir, &["create", "--name", channel])).unwrap();
        }
        Points::init(&dir.path().join("points.db")).unwrap();
        Self {
            dir,
            root,
            issuer,
            store,
        }
    }

    fn identity(&self) -> (Certificate, KeyPair, String) {
        let (cert, key) = leaf(&self.issuer, false);
        let path = self.dir.path().join("leaf.pem");
        fs::write(&path, cert.pem()).unwrap();
        let id = self.store.create(&path).unwrap();
        (cert, key, id)
    }

    fn grant(&self, id: &str, channel: &str, mode: &str) {
        rusty_tak::channel::command(&args(
            &self.dir,
            &["set", "--name", channel, "--id", id, "--mode", mode],
        ))
        .unwrap();
    }

    fn points(&self) -> Arc<Points> {
        Arc::new(Points::open(&self.dir.path().join("points.db"), self.store.clone()).unwrap())
    }

    fn serve(&self, points: Arc<Points>) -> Server {
        let (listener, config) = rusty_tak::listener::bind(
            "127.0.0.1:0".parse().unwrap(),
            &self.dir.path().join("server.pem"),
            &self.dir.path().join("key.pem"),
            &self.dir.path().join("ca.pem"),
        )
        .unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let policy = self.store.clone();
        let stopping = stop.clone();
        let worker = thread::spawn(move || {
            rusty_tak::server::serve_with_federation(
                listener,
                config,
                Some(policy),
                Default::default(),
                stopping,
                Default::default(),
                None,
                Some(points),
                |_, _| {},
            )
        });
        Server {
            address,
            stop,
            worker: Some(worker),
        }
    }

    fn connect(&self, server: &Server, identity: &(Certificate, KeyPair, String)) -> Client {
        let mut roots = RootCertStore::empty();
        roots.add(self.root.der().clone()).unwrap();
        let config = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_client_auth_cert(
                vec![identity.0.der().clone()],
                PrivatePkcs8KeyDer::from(identity.1.serialize_der()).into(),
            )
            .unwrap();
        let socket = TcpStream::connect(server.address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let connection =
            ClientConnection::new(Arc::new(config), ServerName::try_from("localhost").unwrap())
                .unwrap();
        let mut client = StreamOwned::new(connection, socket);
        client.conn.complete_io(&mut client.sock).unwrap();
        client
    }
}

fn args(dir: &tempfile::TempDir, rest: &[&str]) -> Vec<String> {
    let store = dir.path().join("devices.db");
    let mut args = vec![rest[0].to_string(), "--store".into()];
    args.push(store.to_string_lossy().into());
    args.extend(rest[1..].iter().map(|s| s.to_string()));
    args
}

struct Server {
    address: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<std::io::Result<()>>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap().unwrap();
        }
    }
}

/// `(type, uid or linked uid, stale)` for every event read within `wait`.
fn events(client: &mut Client, wait: Duration) -> Vec<(String, String, String)> {
    let deadline = Instant::now() + wait;
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 8192];
    while Instant::now() < deadline {
        match client.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => bytes.extend_from_slice(&buffer[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
    }
    let text = String::from_utf8(bytes).unwrap();
    text.split_inclusive("</event>")
        .filter(|frame| frame.contains("</event>"))
        .map(|frame| {
            let doc = roxmltree::Document::parse(frame.trim()).unwrap();
            let event = doc.root_element();
            let kind = event.attribute("type").unwrap().to_string();
            let uid = doc
                .descendants()
                .find(|n| n.has_tag_name("link"))
                .and_then(|n| n.attribute("uid"))
                .unwrap_or(event.attribute("uid").unwrap())
                .to_string();
            (kind, uid, event.attribute("stale").unwrap().to_string())
        })
        .collect()
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

fn request(channel: serde_json::Value) -> serde_json::Value {
    json!({"name": "RALLY", "latitude": 34.9895, "longitude": -109.985,
           "channel": channel, "expiresAt": now() + 3600.0})
}

fn set_expiry(path: &Path, uid: &str, expires_ms: i64) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE points SET expires_ms=?2 WHERE uid=?1",
            rusqlite::params![uid, expires_ms],
        )
        .unwrap();
}

const SHORT: Duration = Duration::from_millis(600);

#[test]
fn legacy_point_store_adds_red_to_existing_rows() {
    let fixture = Fixture::new();
    let path = fixture.dir.path().join("points.db");
    {
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch(
            "ALTER TABLE points DROP COLUMN color;
             INSERT INTO points(uid,name,latitude,longitude,channel,creator,created_ms,expires_ms,withdrawn_ms)
             VALUES ('old','Legacy point',34.9,-109.9,'ops','creator',1000,3000,2000);",
        )
        .unwrap();
    }

    // A second open also verifies the migration is idempotent.
    for _ in 0..2 {
        let point = fixture.points().get("old").unwrap().unwrap();
        assert_eq!(point.color, -65536);
        assert_eq!(point.name, "Legacy point");
        assert_eq!(point.expires_ms, 3000);
        assert_eq!(point.withdrawn_ms, Some(2000));
    }
}

#[test]
fn shared_point_follows_current_grants_through_join_restart_expiry_and_withdrawal() {
    let fixture = Fixture::new();
    let creator = fixture.identity();
    let viewer = fixture.identity();
    let outsider = fixture.identity();
    let other_sender = fixture.identity();
    let revoked = fixture.identity();
    fixture.grant(&creator.2, "ops", "both");
    fixture.grant(&creator.2, "other", "receive");
    fixture.grant(&viewer.2, "ops", "receive");
    fixture.grant(&revoked.2, "ops", "receive");
    fixture.grant(&outsider.2, "other", "receive");
    fixture.grant(&other_sender.2, "ops", "both");

    let points = fixture.points();
    let server = fixture.serve(points.clone());
    let mut live = fixture.connect(&server, &viewer);
    let mut outside = fixture.connect(&server, &outsider);
    let mut revoked_session = fixture.connect(&server, &revoked);
    thread::sleep(Duration::from_millis(200));

    // Exactly one channel, with send access.
    for (channel, refusal) in [
        (json!("other"), 403),
        (json!(["ops", "other"]), 400),
        (json!(null), 400),
    ] {
        assert_eq!(
            points
                .create(&creator.2, &request(channel))
                .unwrap_err()
                .status(),
            refusal
        );
    }
    assert_eq!(
        points
            .create(&viewer.2, &request(json!("ops")))
            .unwrap_err()
            .status(),
        403
    );
    let rally = points.create(&creator.2, &request(json!("ops"))).unwrap();
    assert_eq!(rally.color, -65536);
    let mut gone = points.create(&creator.2, &request(json!("ops"))).unwrap();
    let stale = rusty_tak::shared_point::zulu(rally.expires_ms);
    let delivered = events(&mut live, SHORT);
    assert!(delivered.contains(&("b-m-p-s-m".into(), rally.uid.clone(), stale.clone())));
    assert_eq!(delivered.len(), 2, "{delivered:?}");
    assert!(events(&mut outside, SHORT).is_empty());
    assert_eq!(events(&mut revoked_session, SHORT).len(), 2);

    // Revoked while disconnected: nothing on reconnect. Reconnect: replay.
    drop(revoked_session);
    fixture.grant(&revoked.2, "ops", "none");
    let mut revoked_session = fixture.connect(&server, &revoked);
    assert!(events(&mut revoked_session, SHORT).is_empty());
    drop(live);
    let mut live = fixture.connect(&server, &viewer);
    assert_eq!(events(&mut live, SHORT).len(), 2);

    // Only the creator, while it keeps send access, can withdraw.
    assert_eq!(
        points.withdraw(&gone.uid, &other_sender.2),
        Err(Refusal::Forbidden(
            "Only the point's creator can withdraw it."
        ))
    );
    assert_eq!(
        points.withdraw(&gone.uid, &outsider.2),
        Err(Refusal::NotFound)
    );
    fixture.grant(&creator.2, "ops", "receive");
    assert_eq!(
        points.withdraw(&gone.uid, &creator.2).unwrap_err().status(),
        403
    );
    fixture.grant(&creator.2, "ops", "both");
    gone = points.withdraw(&gone.uid, &creator.2).unwrap();
    assert!(gone.withdrawn_ms.is_some());
    let removed = events(&mut live, SHORT);
    assert_eq!(removed.len(), 1);
    assert_eq!(
        (removed[0].0.as_str(), &removed[0].1),
        ("t-x-d-d", &gone.uid)
    );
    assert_eq!(
        points.withdraw(&gone.uid, &creator.2).unwrap_err().status(),
        409
    );
    drop((live, outside, revoked_session));
    drop(server);

    // Restart: the active point returns with its original expiry, the
    // withdrawn one only as a removal.
    let points = fixture.points();
    let server = fixture.serve(points.clone());
    let mut live = fixture.connect(&server, &viewer);
    let replayed = events(&mut live, SHORT);
    assert_eq!(
        replayed
            .iter()
            .map(|e| (e.0.as_str(), e.1.as_str()))
            .collect::<Vec<_>>(),
        [
            ("b-m-p-s-m", rally.uid.as_str()),
            ("t-x-d-d", gone.uid.as_str())
        ]
    );
    assert_eq!(replayed[0].2, stale);

    // Expiry: a removal at the stated time, then neither replay nor restart restores it.
    let expires = (now() * 1000.0) as i64 + 800;
    set_expiry(&fixture.dir.path().join("points.db"), &rally.uid, expires);
    let expired = events(&mut live, Duration::from_millis(2000));
    assert_eq!(expired.len(), 1, "{expired:?}");
    assert_eq!(
        (expired[0].0.as_str(), &expired[0].1),
        ("t-x-d-d", &rally.uid)
    );
    assert!(points.active((now() * 1000.0) as i64).unwrap().is_empty());
    drop(live);
    drop(server);
    let server = fixture.serve(fixture.points());
    let mut live = fixture.connect(&server, &viewer);
    let after = events(&mut live, SHORT);
    assert!(after.iter().all(|e| e.0 == "t-x-d-d"), "{after:?}");
    assert_eq!(after.len(), 2);
}
