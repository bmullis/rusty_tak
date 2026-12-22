//! Integration tests for browser-map HTTPS keep-alive, concurrency, WAL reads,
//! revocation enforcement, and bounded transport protections.
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, KeyUsagePurpose,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use rusty_tak::{
    browser_map::BrowserMap,
    channel, device, https,
    shared_point::{Points, zulu},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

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

fn channel_args(dir: &Path, rest: &[&str]) -> Vec<String> {
    let store = dir.join("devices.sqlite");
    let mut args = vec![rest[0].to_string(), "--store".into()];
    args.push(store.to_string_lossy().into());
    args.extend(rest[1..].iter().map(|s| s.to_string()));
    args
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
        let store = device::Store::init(&dir.path().join("devices.sqlite")).unwrap();
        for name in ["ops", "aux"] {
            channel::command(&channel_args(dir.path(), &["create", "--name", name])).unwrap();
        }
        Points::init(&dir.path().join("points.sqlite")).unwrap();

        let assets = dir.path().join("assets");
        fs::create_dir_all(assets.join("assets")).unwrap();
        fs::write(
            assets.join("index.html"),
            "<!doctype html><title>map</title>",
        )
        .unwrap();
        fs::write(assets.join("assets/app.js"), "console.log('ok')").unwrap();
        fs::write(assets.join("assets/app.css"), "body{}").unwrap();

        let basemap = dir.path().join("basemap");
        fs::create_dir_all(basemap.join("12/789")).unwrap();
        fs::write(basemap.join("12/789/1606.png"), PIXEL_PNG).unwrap();
        fs::write(
            basemap.join("metadata.json"),
            r#"{"name":"Test area","attribution":"Synthetic","format":"png","minzoom":10,"maxzoom":14,"bounds":[-110.02,34.98,-109.97,35.02]}"#,
        )
        .unwrap();

        Self {
            dir,
            root,
            issuer,
            store,
        }
    }

    fn identity(&self, name: &str) -> (Certificate, KeyPair, String) {
        let (cert, key) = leaf(&self.issuer, false);
        let path = self.dir.path().join(format!("{name}.pem"));
        fs::write(&path, cert.pem()).unwrap();
        let id = self.store.create(&path).unwrap();
        (cert, key, id)
    }

    fn grant(&self, id: &str, name: &str, mode: &str) {
        channel::command(&channel_args(
            self.dir.path(),
            &["set", "--name", name, "--id", id, "--mode", mode],
        ))
        .unwrap();
    }

    fn client_config(&self, identity: &(Certificate, KeyPair, String)) -> Arc<ClientConfig> {
        let mut roots = RootCertStore::empty();
        roots.add(self.root.der().clone()).unwrap();
        Arc::new(
            ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_client_auth_cert(
                    vec![identity.0.der().clone()],
                    PrivatePkcs8KeyDer::from(identity.1.serialize_der()).into(),
                )
                .unwrap(),
        )
    }

    fn start_map(&self, options: https::Options) -> (SocketAddr, Arc<BrowserMap>, Arc<Points>) {
        let points = Arc::new(
            Points::open(&self.dir.path().join("points.sqlite"), self.store.clone()).unwrap(),
        );
        let map = Arc::new(
            BrowserMap::open(
                rusty_tak::store_registry::StoreRegistry::from_devices(self.store.clone())
                    .with_points(Some(points.clone())),
                &self.dir.path().join("assets"),
                None,
                Some(&self.dir.path().join("basemap")),
            )
            .unwrap(),
        );
        let (listener, tls) = https::bind(
            "127.0.0.1:0".parse().unwrap(),
            &self.dir.path().join("server.pem"),
            &self.dir.path().join("key.pem"),
            &self.dir.path().join("ca.pem"),
        )
        .unwrap();
        let address = listener.local_addr().unwrap();
        let handler_map = map.clone();
        thread::spawn(move || {
            let _ = https::serve_with_options(listener, tls, options, move |req| {
                handler_map.handle(req)
            });
        });
        (address, map, points)
    }
}

struct KeepAliveClient {
    stream: StreamOwned<ClientConnection, TcpStream>,
    buf: Vec<u8>,
}

impl KeepAliveClient {
    fn connect(address: SocketAddr, config: Arc<ClientConfig>) -> Self {
        let socket = TcpStream::connect(address).unwrap();
        socket.set_nodelay(true).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let conn =
            ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap();
        Self {
            stream: StreamOwned::new(conn, socket),
            buf: Vec::new(),
        }
    }

    fn connect_when_slot_available(address: SocketAddr, config: Arc<ClientConfig>) -> Self {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let mut client = Self::connect(address, config.clone());
            let mut result = Ok(());
            while client.stream.conn.is_handshaking() {
                match client.stream.conn.complete_io(&mut client.stream.sock) {
                    Ok(_) => {}
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
            }
            match result {
                Ok(()) => return client,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::UnexpectedEof
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::BrokenPipe
                    ) && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("failed to establish TLS connection before deadline: {e:?}"),
            }
        }
    }

    fn raw_request(&mut self, raw: &[u8]) -> (u16, String, Vec<u8>) {
        self.stream.write_all(raw).unwrap();
        self.stream.flush().unwrap();
        self.read_response()
    }

    fn get(&mut self, target: &str) -> (u16, String, Vec<u8>) {
        let raw = format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        self.raw_request(raw.as_bytes())
    }

    fn read_response(&mut self) -> (u16, String, Vec<u8>) {
        let header_end = loop {
            if let Some(pos) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            let mut chunk = [0u8; 4096];
            let n = self.stream.read(&mut chunk).unwrap();
            assert!(n > 0, "unexpected EOF while reading response headers");
            self.buf.extend_from_slice(&chunk[..n]);
        };
        let head = std::str::from_utf8(&self.buf[..header_end - 4])
            .unwrap()
            .to_owned();
        let status: u16 = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let content_length: usize = head
            .lines()
            .skip(1)
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().ok())
                    .flatten()
            })
            .unwrap_or(0);
        self.buf.drain(..header_end);
        while self.buf.len() < content_length {
            let mut chunk = [0u8; 4096];
            let n = self.stream.read(&mut chunk).unwrap();
            assert!(n > 0, "unexpected EOF while reading response body");
            self.buf.extend_from_slice(&chunk[..n]);
        }
        let body: Vec<u8> = self.buf.drain(..content_length).collect();
        (status, head, body)
    }

    fn expect_closed(&mut self) {
        let mut byte = [0u8; 1];
        match self.stream.read(&mut byte) {
            Ok(0) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::BrokenPipe
                ) => {}
            other => panic!("expected closed connection, got {other:?}"),
        }
    }
}

fn cot_track(uid: &str, callsign: &str) -> Vec<u8> {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let time = zulu(now_ms);
    let stale = zulu(now_ms + 120_000);
    format!(
        r#"<event version="2.0" uid="{uid}" type="a-f-G" time="{time}" start="{time}" stale="{stale}" how="m-g"><point lat="35.0" lon="-109.99" hae="0" ce="0" le="0"/><detail><contact callsign="{callsign}"/></detail></event>"#
    )
    .into_bytes()
}

#[test]
fn concurrent_tiles_polls_and_grant_commits_return_no_503_and_reuse_keep_alive() {
    let fixture = Fixture::new();
    let sender = fixture.identity("sender");
    let viewer = fixture.identity("viewer");
    let churning = fixture.identity("churning");
    fixture.grant(&sender.2, "ops", "both");
    fixture.grant(&viewer.2, "ops", "receive");

    let (address, map, points) = fixture.start_map(https::Options::browser_map());
    map.observe(sender.0.der(), &cot_track("alpha-1", "ALPHA"))
        .unwrap();
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        + 3600.0;
    points
        .create(
            &sender.2,
            &json!({
                "name": "RALLY",
                "latitude": 34.99,
                "longitude": -109.985,
                "channel": "ops",
                "expiresAt": expires,
            }),
        )
        .unwrap();

    // 24 concurrent persistent clients exceed the old 16-connection limit.
    let clients = 24;
    let requests_per_client = 25;
    let start = Arc::new(Barrier::new(clients + 1));
    let done = Arc::new(AtomicBool::new(false));
    let dir_path = fixture.dir.path().to_path_buf();
    let churn_id = churning.2.clone();
    let writer_start = start.clone();
    let writer_done = done.clone();
    let writer = thread::spawn(move || {
        writer_start.wait();
        let mut commits = 0usize;
        while !writer_done.load(Ordering::Acquire) || commits < 30 {
            let mode = if commits.is_multiple_of(2) {
                "receive"
            } else {
                "none"
            };
            channel::command(&channel_args(
                &dir_path,
                &["set", "--name", "aux", "--id", &churn_id, "--mode", mode],
            ))
            .unwrap();
            commits += 1;
            if commits >= 80 && writer_done.load(Ordering::Acquire) {
                break;
            }
        }
        commits
    });

    let config = fixture.client_config(&viewer);
    let mut workers = Vec::new();
    for worker_index in 0..clients {
        let config = config.clone();
        let barrier = start.clone();
        workers.push(thread::spawn(move || {
            let mut client = KeepAliveClient::connect(address, config);
            barrier.wait();
            for step in 0..requests_per_client {
                if (worker_index + step).is_multiple_of(3) {
                    let (status, head, body) = client.get("/map/api/tracks");
                    assert_eq!(status, 200, "unexpected tracks status: {head}");
                    assert!(
                        head.contains("Connection: keep-alive\r\n"),
                        "missing keep-alive: {head}"
                    );
                    assert!(head.contains("Cache-Control: no-store\r\n"));
                    let snapshot: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(snapshot["tracks"].as_array().unwrap().len(), 1);
                    assert_eq!(snapshot["sharing"]["points"].as_array().unwrap().len(), 1);
                } else {
                    let (status, head, body) = client.get("/map/basemap/12/789/1606.png");
                    assert_eq!(status, 200, "unexpected tile status: {head}");
                    assert!(
                        head.contains("Connection: keep-alive\r\n"),
                        "missing keep-alive: {head}"
                    );
                    assert!(head.contains("Cache-Control: no-store\r\n"));
                    assert_eq!(body, PIXEL_PNG);
                }
            }
        }));
    }

    for worker in workers {
        worker.join().unwrap();
    }
    done.store(true, Ordering::Release);
    let commits = writer.join().unwrap();
    assert!(commits >= 30);
}

#[test]
fn keep_alive_enforces_revocation_and_fail_closed_store_errors_immediately() {
    let fixture = Fixture::new();
    let sender = fixture.identity("sender");
    let viewer = fixture.identity("viewer");
    let survivor = fixture.identity("survivor");
    fixture.grant(&sender.2, "ops", "both");
    fixture.grant(&viewer.2, "ops", "receive");
    fixture.grant(&survivor.2, "ops", "receive");

    let (address, map, points) = fixture.start_map(https::Options::browser_map());
    map.observe(sender.0.der(), &cot_track("alpha-1", "ALPHA"))
        .unwrap();
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        + 3600.0;
    points
        .create(
            &sender.2,
            &json!({
                "name": "RALLY",
                "latitude": 34.99,
                "longitude": -109.985,
                "channel": "ops",
                "expiresAt": expires,
            }),
        )
        .unwrap();

    let mut client = KeepAliveClient::connect(address, fixture.client_config(&viewer));
    let (status, head, body) = client.get("/map/api/tracks");
    assert_eq!(status, 200);
    assert!(head.contains("Connection: keep-alive\r\n"));
    let snapshot: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(snapshot["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["sharing"]["points"].as_array().unwrap().len(), 1);

    // Channel revocation takes effect on the very next request over the reused TLS socket.
    fixture.grant(&viewer.2, "ops", "none");
    let (status, head, body) = client.get("/map/api/tracks");
    assert_eq!(status, 200);
    assert!(head.contains("Connection: keep-alive\r\n"));
    let snapshot: Value = serde_json::from_slice(&body).unwrap();
    assert!(snapshot["tracks"].as_array().unwrap().is_empty());
    assert!(snapshot["sharing"]["points"].as_array().unwrap().is_empty());

    // Disabling the device immediately returns 403 and closes the persistent connection.
    fixture.store.disable(&viewer.2).unwrap();
    let (status, head, _) = client.get("/map/basemap/12/789/1606.png");
    assert_eq!(status, 403);
    assert!(head.contains("Connection: close\r\n"));
    client.expect_closed();

    // Genuine store removal still fails closed with 503 on an open keep-alive socket.
    let mut second = KeepAliveClient::connect(address, fixture.client_config(&survivor));
    let (status, head, body) = second.get("/map/basemap/12/789/1606.png");
    assert_eq!(status, 200);
    assert!(head.contains("Connection: keep-alive\r\n"));
    assert_eq!(body, PIXEL_PNG);

    fs::remove_file(fixture.dir.path().join("devices.sqlite")).unwrap();
    let (status, head, _) = second.get("/map/basemap/12/789/1606.png");
    assert_eq!(status, 503);
    assert!(head.contains("Connection: close\r\n"));
    second.expect_closed();
}

#[test]
fn https_keep_alive_enforces_connection_request_idle_and_framing_limits() {
    let fixture = Fixture::new();
    let viewer = fixture.identity("viewer");
    let (address, _, _) = fixture.start_map(https::Options {
        max_connections: 2,
        keep_alive: true,
        request_timeout: Duration::from_secs(2),
        idle_timeout: Duration::from_millis(250),
        max_requests_per_connection: 2,
    });
    let config = fixture.client_config(&viewer);

    // Hold both allowed connection slots open.
    let mut first = KeepAliveClient::connect(address, config.clone());
    let (status, head, _) = first.get("/map/basemap/12/789/1606.png");
    assert_eq!(status, 200);
    assert!(head.contains("Connection: keep-alive\r\n"));

    let mut second = KeepAliveClient::connect(address, config.clone());
    let (status, head, _) = second.get("/map/basemap/12/789/1606.png");
    assert_eq!(status, 200);
    assert!(head.contains("Connection: keep-alive\r\n"));

    // A third concurrent connection is rejected while both slots are active.
    let mut rejected = KeepAliveClient::connect(address, config.clone());
    let _ = rejected
        .stream
        .write_all(b"GET /map/basemap/12/789/1606.png HTTP/1.1\r\nHost: localhost\r\n\r\n");
    let _ = rejected.stream.flush();
    rejected.expect_closed();

    // Reaching max_requests_per_connection sends Connection: close and frees the slot.
    let (status, head, _) = first.get("/map/basemap/12/789/1606.png");
    assert_eq!(status, 200);
    assert!(head.contains("Connection: close\r\n"));
    first.expect_closed();

    // Wait for first's server thread to release its ActiveSlot, verifying slot reuse
    // while second is still open.
    let mut reused = KeepAliveClient::connect_when_slot_available(address, config.clone());
    let (status, head, _) = reused.raw_request(
        b"GET /map/basemap/12/789/1606.png HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(status, 200);
    assert!(head.contains("Connection: close\r\n"));
    reused.expect_closed();

    // An idle keep-alive connection closes after idle_timeout.
    thread::sleep(Duration::from_millis(450));
    second.expect_closed();

    // Ambiguous framing is rejected with 400 and closes the connection.
    for raw in [
        b"GET /map/api/tracks HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n"
            .as_slice(),
        b"GET /map/api/tracks HTTP/1.1\r\nHost: localhost\n\nGET /map/api/tracks HTTP/1.1\r\nHost: localhost\r\n\r\n"
            .as_slice(),
        b"POST /map/api/points HTTP/1.1\r\nHost: localhost\r\nContent-Length: +5\r\n\r\nhello"
            .as_slice(),
    ] {
        let mut bad = KeepAliveClient::connect_when_slot_available(address, config.clone());
        let (status, head, _) = bad.raw_request(raw);
        assert_eq!(status, 400, "unexpected status for malformed request");
        assert!(head.contains("Connection: close\r\n"));
        bad.expect_closed();
    }
}
