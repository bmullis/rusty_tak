//! Integration tests for the integrated Operator Admin Console (Stage 1 & Stage 2).
use base64::{Engine, engine::general_purpose::STANDARD};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use rusty_tak::{
    browser_map::BrowserMap,
    device,
    enrollment::Enrollment,
    https::{self, Request},
    listener,
    mission::Missions,
    monitor::Monitor,
    package, plugin, profile, server,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read, Write},
    net::{SocketAddr, TcpStream},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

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
        fs::write(dir.path().join("ca.pem"), root.pem()).unwrap();
        fs::write(dir.path().join("ca.key"), key.serialize_pem()).unwrap();
        let issuer = Issuer::new(params, key);
        let (cert, server_key) = leaf(&issuer, true);
        fs::write(dir.path().join("server.pem"), cert.pem()).unwrap();
        fs::write(dir.path().join("key.pem"), server_key.serialize_pem()).unwrap();
        let store = device::Store::init(&dir.path().join("devices.sqlite")).unwrap();

        let assets = dir.path().join("assets");
        fs::create_dir_all(assets.join("assets")).unwrap();
        fs::write(
            assets.join("index.html"),
            "<!doctype html><title>map</title>",
        )
        .unwrap();
        fs::write(assets.join("assets/app.js"), "console.log('ok')").unwrap();
        fs::write(assets.join("assets/app.css"), "body{}").unwrap();

        Self {
            dir,
            root,
            issuer,
            store,
        }
    }

    fn identity(&self, name: &str, register: bool) -> (Certificate, KeyPair, String) {
        let (cert, key) = leaf(&self.issuer, false);
        let path = self.dir.path().join(format!("{name}.pem"));
        fs::write(&path, cert.pem()).unwrap();
        let id = if register {
            self.store.create(&path).unwrap()
        } else {
            device::identity(cert.der())
        };
        (cert, key, id)
    }

    fn client_config(
        &self,
        identity: Option<&(Certificate, KeyPair, String)>,
    ) -> Arc<ClientConfig> {
        let mut roots = RootCertStore::empty();
        roots.add(self.root.der().clone()).unwrap();
        let builder = ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots);
        Arc::new(match identity {
            Some((cert, key, _)) => builder
                .with_client_auth_cert(
                    vec![cert.der().clone()],
                    PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
                )
                .unwrap(),
            None => builder.with_no_client_auth(),
        })
    }

    fn start_map(&self, monitor: Monitor) -> SocketAddr {
        self.start_map_configured(monitor, None, None, None, None)
    }

    fn start_map_configured(
        &self,
        monitor: Monitor,
        missions: Option<Missions>,
        packages: Option<package::Store>,
        profiles: Option<profile::Store>,
        plugins: Option<plugin::Store>,
    ) -> SocketAddr {
        let map = Arc::new(
            BrowserMap::open(
                self.store.clone(),
                &self.dir.path().join("assets"),
                None,
                None,
            )
            .unwrap()
            .with_monitor(monitor)
            .with_missions(missions)
            .with_packages(packages)
            .with_profiles(profiles)
            .with_plugins(plugins),
        );
        let (listener, tls) = https::bind(
            "127.0.0.1:0".parse().unwrap(),
            &self.dir.path().join("server.pem"),
            &self.dir.path().join("key.pem"),
            &self.dir.path().join("ca.pem"),
        )
        .unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            let _ =
                https::serve_with_options(listener, tls, https::Options::browser_map(), move |r| {
                    map.handle(r)
                });
        });
        addr
    }
}

fn https_request(
    address: SocketAddr,
    config: Arc<ClientConfig>,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> (u16, String, Vec<u8>) {
    let socket = TcpStream::connect(address).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let conn = ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap();
    let mut stream = StreamOwned::new(conn, socket);
    let mut wire = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    for (k, v) in headers {
        wire.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() || matches!(method, "POST" | "PUT") {
        wire.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    wire.push_str("\r\n");
    stream.write_all(wire.as_bytes()).unwrap();
    if !body.is_empty() {
        stream.write_all(body).unwrap();
    }
    stream.flush().unwrap();
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    let end = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response header terminator");
    let head = std::str::from_utf8(&response[..end]).unwrap().to_owned();
    let status = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    (status, head, response[end + 4..].to_vec())
}

fn parse_json(body: &[u8]) -> Value {
    serde_json::from_slice(body)
        .unwrap_or_else(|e| panic!("invalid JSON ({e}): {}", String::from_utf8_lossy(body)))
}

#[test]
fn auth_csrf_and_capability_boundaries_on_every_admin_endpoint() {
    let fixture = Fixture::new();
    let admin = fixture.identity("admin", true);
    let viewer = fixture.identity("viewer", true);
    let unregistered = fixture.identity("unregistered", false);
    fixture.store.set_admin(&admin.2, true).unwrap();

    let addr = fixture.start_map(Monitor::default());
    let anon_cfg = fixture.client_config(None);
    let unreg_cfg = fixture.client_config(Some(&unregistered));
    let viewer_cfg = fixture.client_config(Some(&viewer));
    let admin_cfg = fixture.client_config(Some(&admin));

    // Capability discovery on /map/api/tracks
    let (status, head, body) =
        https_request(addr, viewer_cfg.clone(), "GET", "/map/api/tracks", &[], b"");
    assert_eq!(status, 200);
    assert!(head.contains("Cache-Control: no-store"));
    assert_eq!(parse_json(&body)["isAdmin"], false);

    let (status, _, body) =
        https_request(addr, admin_cfg.clone(), "GET", "/map/api/tracks", &[], b"");
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body)["isAdmin"], true);

    let endpoints = [
        ("GET", "/map/api/admin/status"),
        ("GET", "/map/api/admin/devices"),
        ("POST", "/map/api/admin/devices"),
        (
            "POST",
            &format!("/map/api/admin/devices/{}/status", viewer.2),
        ),
        ("GET", "/map/api/admin/channels"),
        ("POST", "/map/api/admin/channels"),
        ("PUT", "/map/api/admin/channels/ops/grants"),
        ("GET", "/map/api/admin/enrollments"),
        ("POST", "/map/api/admin/enrollments"),
        ("POST", "/map/api/admin/enrollments/kit/disable"),
        ("GET", "/map/api/admin/missions"),
        ("PUT", "/map/api/admin/missions/alpha/channel"),
        ("GET", "/map/api/admin/packages"),
        ("GET", "/map/api/admin/profiles"),
        ("GET", "/map/api/admin/plugins"),
        ("GET", "/map/api/admin/audit"),
    ];
    let ok_headers = [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ];

    // Unauthenticated -> 401; unregistered & non-admin -> 403 on EVERY endpoint
    for (method, path) in &endpoints {
        let body = if *method == "GET" {
            b"".as_slice()
        } else {
            b"{}".as_slice()
        };
        let (status, head, _) =
            https_request(addr, anon_cfg.clone(), method, path, &ok_headers, body);
        assert_eq!(status, 401, "anon {method} {path}");
        assert!(head.contains("Cache-Control: no-store"));

        let (status, _, _) =
            https_request(addr, unreg_cfg.clone(), method, path, &ok_headers, body);
        assert_eq!(status, 403, "unreg {method} {path}");

        let (status, head, _) =
            https_request(addr, viewer_cfg.clone(), method, path, &ok_headers, body);
        assert_eq!(status, 403, "viewer {method} {path}");
        assert!(head.contains("Cache-Control: no-store"));
    }

    // CSRF checks on every mutating endpoint even for an authenticated admin
    for (method, path) in endpoints.iter().filter(|(m, _)| *m != "GET") {
        // Missing Origin
        let (status, _, _) = https_request(
            addr,
            admin_cfg.clone(),
            method,
            path,
            &[("Content-Type", "application/json")],
            b"{}",
        );
        assert_eq!(status, 403, "missing Origin {method} {path}");

        // Cross-origin Origin
        let (status, _, _) = https_request(
            addr,
            admin_cfg.clone(),
            method,
            path,
            &[
                ("Origin", "https://evil.example"),
                ("Content-Type", "application/json"),
            ],
            b"{}",
        );
        assert_eq!(status, 403, "evil Origin {method} {path}");

        // Non-JSON Content-Type
        let (status, _, _) = https_request(
            addr,
            admin_cfg.clone(),
            method,
            path,
            &[
                ("Origin", "https://localhost"),
                ("Content-Type", "text/plain"),
            ],
            b"{}",
        );
        assert_eq!(status, 403, "non-JSON Content-Type {method} {path}");
    }

    // Self-disable safeguard: admin cannot disable themselves
    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "POST",
        &format!("/map/api/admin/devices/{}/status", admin.2),
        &ok_headers,
        br#"{"enabled":false}"#,
    );
    assert_eq!(status, 409);
    assert!(
        parse_json(&body)["error"]
            .as_str()
            .unwrap()
            .contains("cannot disable your own")
    );
    assert!(fixture.store.is_admin(&admin.2).unwrap());
}

#[test]
fn core_operations_live_cot_revocation_and_enrollment_isolation() {
    let fixture = Fixture::new();
    let admin = fixture.identity("admin", true);
    let peer = fixture.identity("peer", true);
    fixture.store.set_admin(&admin.2, true).unwrap();

    // Start live CoT server sharing Monitor with BrowserMap
    let monitor = Monitor::default();
    let (cot_listener, cot_tls) = listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &fixture.dir.path().join("server.pem"),
        &fixture.dir.path().join("key.pem"),
        &fixture.dir.path().join("ca.pem"),
    )
    .unwrap();
    let cot_addr = cot_listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let cot_stop = stop.clone();
    let cot_monitor = monitor.clone();
    let cot_store = fixture.store.clone();
    let cot_thread = thread::spawn(move || {
        let _ = server::serve_with_monitor(
            cot_listener,
            cot_tls,
            Some(cot_store),
            server::Limits::default(),
            cot_stop,
            cot_monitor,
            |_, _| {},
        );
    });

    // Wait for CoT listener to become ready
    let deadline = Instant::now() + Duration::from_secs(5);
    while !monitor.snapshot().ready && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(monitor.snapshot().ready);

    let map_addr = fixture.start_map(monitor.clone());
    let admin_cfg = fixture.client_config(Some(&admin));
    let ok_headers = [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ];

    // 1. Create channel "ops"
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/channels",
        &ok_headers,
        br#"{"name":"ops"}"#,
    );
    assert_eq!(status, 201);
    assert_eq!(parse_json(&body)["name"], "ops");

    // Duplicate channel -> 409
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/channels",
        &ok_headers,
        br#"{"name":"ops"}"#,
    );
    assert_eq!(status, 409);

    // 2. Register a new local user via POST /map/api/admin/devices
    let (local_cert, local_key) = leaf(&fixture.issuer, false);
    let local_id = device::identity(local_cert.der());
    let register_body = serde_json::to_vec(&json!({
        "name": "dispatch-01",
        "certificate": local_cert.pem(),
    }))
    .unwrap();
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/devices",
        &ok_headers,
        &register_body,
    );
    assert_eq!(status, 201);
    let created = parse_json(&body);
    assert_eq!(created["id"], local_id);
    assert_eq!(created["name"], "dispatch-01");
    assert_eq!(created["admin"], false);
    assert!(!fixture.store.is_admin(&local_id).unwrap());

    // Duplicate registration -> 409
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/devices",
        &ok_headers,
        &register_body,
    );
    assert_eq!(status, 409);

    // 3. Grant directional channel memberships
    for (id, mode) in [(&local_id, "both"), (&peer.2, "receive")] {
        let body = serde_json::to_vec(&json!({ "id": id, "mode": mode })).unwrap();
        let (status, _, _) = https_request(
            map_addr,
            admin_cfg.clone(),
            "PUT",
            "/map/api/admin/channels/ops/grants",
            &ok_headers,
            &body,
        );
        assert_eq!(status, 200);
    }
    assert!(fixture.store.can_relay(&local_id, &peer.2).unwrap());
    assert!(!fixture.store.can_relay(&peer.2, &local_id).unwrap());

    // Verify channels list reflects member/sender/receiver counts
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/channels",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let channels = parse_json(&body);
    assert_eq!(channels["channels"][0]["name"], "ops");
    assert_eq!(channels["channels"][0]["memberCount"], 2);
    assert_eq!(channels["channels"][0]["senderCount"], 1);
    assert_eq!(channels["channels"][0]["receiverCount"], 2);

    // 4. Open a live CoT session as dispatch-01 and verify Monitor telemetry in /status
    let local_identity = (local_cert, local_key, local_id.clone());
    let cot_socket = TcpStream::connect(cot_addr).unwrap();
    cot_socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    cot_socket
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let cot_conn = ClientConnection::new(
        fixture.client_config(Some(&local_identity)),
        ServerName::try_from("localhost").unwrap(),
    )
    .unwrap();
    let mut cot_stream = StreamOwned::new(cot_conn, cot_socket);
    let ping = b"<event version=\"2.0\" uid=\"ping\" type=\"t-x-c-t\"/>";
    cot_stream.write_all(ping).unwrap();
    cot_stream.flush().unwrap();
    let mut echo = vec![0u8; ping.len()];
    cot_stream.read_exact(&mut echo).unwrap();
    assert_eq!(echo.as_slice(), ping.as_slice());

    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/status",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let stat = parse_json(&body);
    assert_eq!(stat["ready"], true);
    assert!(stat["connections"].as_u64().unwrap() >= 1);
    assert!(stat["sessions"].as_u64().unwrap() >= 1);
    assert_eq!(stat["counts"]["devices"]["total"], 3);
    assert_eq!(stat["counts"]["channels"]["total"], 1);

    // 5. Disable dispatch-01 via admin API -> live CoT session must close immediately!
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        &format!("/map/api/admin/devices/{local_id}/status"),
        &ok_headers,
        br#"{"enabled":false}"#,
    );
    assert_eq!(status, 200);

    // Hold a partial frame and read until EOF/error proving the watcher closed the socket
    let _ = cot_stream.write_all(b"<event");
    let _ = cot_stream.flush();
    let mut closed = false;
    let mut buf = [0u8; 64];
    let close_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < close_deadline {
        match cot_stream.read(&mut buf) {
            Ok(0) | Err(_) => {
                closed = true;
                break;
            }
            Ok(_) => {}
        }
    }
    assert!(
        closed,
        "disabling device via admin API must close active CoT session"
    );

    // Re-enable dispatch-01 and verify it is admitted again
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        &format!("/map/api/admin/devices/{local_id}/status"),
        &ok_headers,
        br#"{"enabled":true}"#,
    );
    assert_eq!(status, 200);
    assert!(fixture.store.authorize(&local_id).is_ok());

    // Revoke channel grant via PUT .../grants with mode=none
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "PUT",
        "/map/api/admin/channels/ops/grants",
        &ok_headers,
        &serde_json::to_vec(&json!({ "id": local_id, "mode": "none" })).unwrap(),
    );
    assert_eq!(status, 200);
    assert!(!fixture.store.can_relay(&local_id, &peer.2).unwrap());

    // 6. Create enrollment grant -> secret shown once in 201, never in GET
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/enrollments",
        &ok_headers,
        br#"{"name":"field-kit","uid":"ATAK-KIT-01","ttlSeconds":3600}"#,
    );
    assert_eq!(status, 201);
    let created_grant = parse_json(&body);
    let secret = created_grant["secret"].as_str().unwrap().to_owned();
    assert_eq!(secret.len(), 64);

    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/enrollments",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let body_text = String::from_utf8(body.clone()).unwrap();
    assert!(
        !body_text.contains(&secret),
        "GET enrollments must never expose secret"
    );
    assert!(!body_text.contains("verifier"));
    assert!(!body_text.contains("salt"));
    let list = parse_json(&body);
    assert_eq!(list["enrollments"].as_array().unwrap().len(), 1);
    assert_eq!(list["enrollments"][0]["name"], "field-kit");
    assert_eq!(list["enrollments"][0]["enabled"], true);

    // Enroll a real certificate using the one-time secret and prove enrollment NEVER grants admin!
    let enrollment = Enrollment::new(
        fixture.store.clone(),
        &fixture.dir.path().join("ca.pem"),
        &fixture.dir.path().join("ca.key"),
    )
    .unwrap();
    let mut csr_params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "field-kit");
    csr_params.distinguished_name = dn;
    let csr_key = KeyPair::generate().unwrap();
    let csr = csr_params.serialize_request(&csr_key).unwrap();
    let basic = STANDARD.encode(format!("field-kit:{secret}"));
    let enroll_resp = enrollment.handle(Request {
        method: "POST".into(),
        target: "/Marti/api/tls/signClient/v2?clientUid=ATAK-KIT-01".into(),
        headers: vec![
            ("authorization".into(), format!("Basic {basic}")),
            ("accept".into(), "application/json".into()),
        ],
        body: csr.pem().unwrap().into_bytes(),
        verified_client_leaf: None,
    });
    assert_eq!(enroll_resp.status, 200);
    let signed_der = STANDARD
        .decode(
            parse_json(&enroll_resp.body)["signedCert"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
    let enrolled_id = device::identity(&signed_der);
    assert!(fixture.store.authorize(&enrolled_id).is_ok());
    assert!(
        !fixture.store.is_admin(&enrolled_id).unwrap(),
        "enrollment must never grant admin privileges"
    );

    // Disable enrollment grant -> disables scope AND enrolled certificate
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/enrollments/field-kit/disable",
        &ok_headers,
        b"{}",
    );
    assert_eq!(status, 200);
    assert!(fixture.store.authorize(&enrolled_id).is_err());

    stop.store(true, Ordering::Release);
    let _ = cot_thread.join();
}

#[test]
fn backward_compatible_v2_migration_and_cli_admin_role_management() {
    let fixture = Fixture::new();
    let legacy_path = fixture.dir.path().join("legacy_v2.sqlite");

    // Create a pre-existing schema version 2 device store (without admin_roles or admin column)
    let legacy_cert = leaf(&fixture.issuer, false).0;
    let legacy_id = device::identity(legacy_cert.der());
    {
        let db = rusqlite::Connection::open(&legacy_path).unwrap();
        db.execute_batch(
            "CREATE TABLE devices (id TEXT PRIMARY KEY, enabled INTEGER NOT NULL CHECK(enabled IN (0,1)));
             CREATE TABLE channels (name TEXT PRIMARY KEY);
             CREATE TABLE memberships (
                 channel TEXT NOT NULL REFERENCES channels(name),
                 device TEXT NOT NULL REFERENCES devices(id),
                 send INTEGER NOT NULL CHECK(send IN (0,1)),
                 receive INTEGER NOT NULL CHECK(receive IN (0,1)),
                 PRIMARY KEY(channel, device)
             );
             PRAGMA user_version = 2;",
        )
        .unwrap();
        db.execute("INSERT INTO devices VALUES (?1, 1)", [&legacy_id])
            .unwrap();
        db.execute("INSERT INTO channels VALUES ('ops')", [])
            .unwrap();
        db.execute(
            "INSERT INTO memberships VALUES ('ops', ?1, 1, 1)",
            [&legacy_id],
        )
        .unwrap();
    }

    // Existing v2 store opens cleanly and fails closed for admin
    let store = device::Store::open(&legacy_path).unwrap();
    assert!(store.authorize(&legacy_id).is_ok());
    assert!(store.can_relay(&legacy_id, &legacy_id).unwrap());
    assert!(!store.is_admin(&legacy_id).unwrap());

    // CLI `device init` migrates v2 -> v3 preserving all data
    let bin = env!("CARGO_BIN_EXE_rusty-tak");
    let init_out = Command::new(bin)
        .args(["device", "init", "--store", legacy_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(init_out.status.success(), "{init_out:?}");

    let migrated = device::Store::open(&legacy_path).unwrap();
    assert!(migrated.can_relay(&legacy_id, &legacy_id).unwrap());
    assert!(!migrated.is_admin(&legacy_id).unwrap());

    // CLI `device set-admin --enabled true` promotes device and emits audit_v1
    let promote = Command::new(bin)
        .args([
            "device",
            "set-admin",
            "--store",
            legacy_path.to_str().unwrap(),
            "--id",
            &legacy_id,
            "--enabled",
            "true",
        ])
        .output()
        .unwrap();
    assert!(promote.status.success(), "{promote:?}");
    let stderr = String::from_utf8_lossy(&promote.stderr);
    assert!(stderr.contains("audit_v1") && stderr.contains("event=device_admin outcome=granted"));
    assert!(migrated.is_admin(&legacy_id).unwrap());

    // CLI `device list` shows admin role cleanly
    let list_out = Command::new(bin)
        .args(["device", "list", "--store", legacy_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let stdout = String::from_utf8_lossy(&list_out.stdout);
    assert!(
        stdout.contains(&format!("{legacy_id} enabled admin")),
        "{stdout}"
    );

    // Disabling an admin device causes is_admin to fail closed (false)
    migrated.disable(&legacy_id).unwrap();
    assert!(!migrated.is_admin(&legacy_id).unwrap());
    migrated.set_enabled(&legacy_id, true).unwrap();
    assert!(migrated.is_admin(&legacy_id).unwrap());

    // CLI `device set-admin --enabled false` revokes admin role
    let revoke = Command::new(bin)
        .args([
            "device",
            "set-admin",
            "--store",
            legacy_path.to_str().unwrap(),
            "--id",
            &legacy_id,
            "--enabled",
            "false",
        ])
        .output()
        .unwrap();
    assert!(revoke.status.success());
    assert!(!migrated.is_admin(&legacy_id).unwrap());

    // Missing/deleted store fails closed with Err (maps to 503 in BrowserMap)
    let broken_store = device::Store::open(&legacy_path).unwrap();
    fs::remove_file(&legacy_path).unwrap();
    assert!(broken_store.is_admin(&legacy_id).is_err());
}

#[test]
fn rejects_unknown_json_fields_and_blocks_sibling_cascade_self_disable() {
    let fixture = Fixture::new();
    let admin = fixture.identity("admin", true);
    let peer = fixture.identity("peer", true);
    fixture.store.set_admin(&admin.2, true).unwrap();

    let addr = fixture.start_map(Monitor::default());
    let admin_cfg = fixture.client_config(Some(&admin));
    let ok_headers = [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ];

    // Seed a channel and an enrollment grant for testing all mutating routes
    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/channels",
        &ok_headers,
        br#"{"name":"ops"}"#,
    );
    assert_eq!(status, 201);

    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/enrollments",
        &ok_headers,
        br#"{"name":"admin-kit","uid":"ATAK-ADMIN-KIT","ttlSeconds":3600}"#,
    );
    assert_eq!(status, 201);
    let kit_secret = parse_json(&body)["secret"].as_str().unwrap().to_owned();

    // 1. Unknown/extra JSON keys rejected with 400 on every mutating endpoint
    let (extra_cert, _) = leaf(&fixture.issuer, false);
    let cases = [
        (
            "POST",
            "/map/api/admin/devices".to_owned(),
            serde_json::to_vec(&json!({
                "name": "bad-user",
                "certificate": extra_cert.pem(),
                "admin": true,
            }))
            .unwrap(),
        ),
        (
            "POST",
            format!("/map/api/admin/devices/{}/status", peer.2),
            br#"{"enabled":false,"force":true}"#.to_vec(),
        ),
        (
            "POST",
            "/map/api/admin/channels".to_owned(),
            br#"{"name":"recon","extra":1}"#.to_vec(),
        ),
        (
            "PUT",
            "/map/api/admin/channels/ops/grants".to_owned(),
            serde_json::to_vec(&json!({
                "id": peer.2,
                "mode": "both",
                "admin": true,
            }))
            .unwrap(),
        ),
        (
            "POST",
            "/map/api/admin/enrollments".to_owned(),
            br#"{"name":"kit-bad","ttlSeconds":3600,"admin":true}"#.to_vec(),
        ),
        (
            "POST",
            "/map/api/admin/enrollments/admin-kit/disable".to_owned(),
            br#"{"unexpected":true}"#.to_vec(),
        ),
        (
            "POST",
            "/map/api/admin/enrollments/admin-kit/disable".to_owned(),
            b"not-json".to_vec(),
        ),
    ];
    for (method, path, payload) in &cases {
        let (status, _, body) =
            https_request(addr, admin_cfg.clone(), method, path, &ok_headers, payload);
        assert_eq!(
            status,
            400,
            "expected 400 for {method} {path}, got {status}: {}",
            String::from_utf8_lossy(&body)
        );
    }

    // Also verify empty body works on /disable for a separate disposable grant
    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/enrollments",
        &ok_headers,
        br#"{"name":"disposable-kit","ttlSeconds":3600}"#,
    );
    assert_eq!(status, 201);
    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/enrollments/disposable-kit/disable",
        &ok_headers,
        b"",
    );
    assert_eq!(status, 200);

    // 2. Sibling cascade self-disable safeguard: enroll two certs under admin-kit
    let enrollment = Enrollment::new(
        fixture.store.clone(),
        &fixture.dir.path().join("ca.pem"),
        &fixture.dir.path().join("ca.key"),
    )
    .unwrap();
    let enroll_leaf = || {
        let mut csr_params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, "admin-kit");
        csr_params.distinguished_name = dn;
        let key = KeyPair::generate().unwrap();
        let csr = csr_params.serialize_request(&key).unwrap();
        let basic = STANDARD.encode(format!("admin-kit:{kit_secret}"));
        let resp = enrollment.handle(Request {
            method: "POST".into(),
            target: "/Marti/api/tls/signClient/v2?clientUid=ATAK-ADMIN-KIT".into(),
            headers: vec![
                ("authorization".into(), format!("Basic {basic}")),
                ("accept".into(), "application/json".into()),
            ],
            body: csr.pem().unwrap().into_bytes(),
            verified_client_leaf: None,
        });
        assert_eq!(resp.status, 200);
        let der = STANDARD
            .decode(parse_json(&resp.body)["signedCert"].as_str().unwrap())
            .unwrap();
        let id = device::identity(&der);
        (der, key, id)
    };
    let (sib_a_der, sib_a_key, sib_a_id) = enroll_leaf();
    let (_sib_b_der, _sib_b_key, sib_b_id) = enroll_leaf();
    assert_ne!(sib_a_id, sib_b_id);

    // Promote sibling A to admin via CLI/store
    fixture.store.set_admin(&sib_a_id, true).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(fixture.root.der().clone()).unwrap();
    let sib_a_cfg = Arc::new(
        ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_client_auth_cert(
                vec![sib_a_der.into()],
                PrivatePkcs8KeyDer::from(sib_a_key.serialize_der()).into(),
            )
            .unwrap(),
    );

    // Disabling sibling B as admin sibling A MUST be refused (409) to prevent cascading self-disable
    let (status, _, body) = https_request(
        addr,
        sib_a_cfg.clone(),
        "POST",
        &format!("/map/api/admin/devices/{sib_b_id}/status"),
        &ok_headers,
        br#"{"enabled":false}"#,
    );
    assert_eq!(
        status,
        409,
        "sibling cascade should be refused: {}",
        String::from_utf8_lossy(&body)
    );
    assert!(fixture.store.is_admin(&sib_a_id).unwrap());
    assert!(fixture.store.authorize(&sib_b_id).is_ok());

    // Disabling the shared enrollment scope as admin sibling A MUST also be refused (409)
    let (status, _, _) = https_request(
        addr,
        sib_a_cfg,
        "POST",
        "/map/api/admin/enrollments/admin-kit/disable",
        &ok_headers,
        b"{}",
    );
    assert_eq!(status, 409);
    assert!(fixture.store.is_admin(&sib_a_id).unwrap());
}

fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn stage2_unconfigured_stores_return_clean_empty_responses() {
    let fixture = Fixture::new();
    let admin = fixture.identity("admin", true);
    fixture.store.set_admin(&admin.2, true).unwrap();
    let addr = fixture.start_map(Monitor::default());
    let admin_cfg = fixture.client_config(Some(&admin));

    let (status, head, body) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/status",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(head.contains("Cache-Control: no-store"));
    let stat = parse_json(&body);
    for key in ["missions", "packages", "profiles", "plugins"] {
        assert_eq!(stat["counts"][key]["configured"], false, "{key}");
        assert_eq!(stat["counts"][key]["total"], 0, "{key}");
    }

    for (path, list_key) in [
        ("/map/api/admin/missions", "missions"),
        ("/map/api/admin/packages", "packages"),
        ("/map/api/admin/profiles", "profiles"),
        ("/map/api/admin/plugins", "plugins"),
    ] {
        let (status, head, body) = https_request(addr, admin_cfg.clone(), "GET", path, &[], b"");
        assert_eq!(status, 200, "{path}");
        assert!(head.contains("Cache-Control: no-store"), "{path}");
        let json = parse_json(&body);
        assert_eq!(json["configured"], false, "{path}");
        assert_eq!(json[list_key].as_array().unwrap().len(), 0, "{path}");
    }

    // Mutating unconfigured missions still rejects unknown JSON fields (400) and returns 409 for valid input
    let ok_headers = [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ];
    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "PUT",
        "/map/api/admin/missions/alpha/channel",
        &ok_headers,
        br#"{"channel":"ops","extra":true}"#,
    );
    assert_eq!(status, 400);

    let (status, _, _) = https_request(
        addr,
        admin_cfg,
        "PUT",
        "/map/api/admin/missions/alpha/channel",
        &ok_headers,
        br#"{"channel":"ops"}"#,
    );
    assert_eq!(status, 409);
}

#[test]
fn stage2_populated_stores_mission_channel_bind_and_sanitized_audit_log() {
    let fixture = Fixture::new();
    let admin = fixture.identity("admin", true);
    let operator_peer = fixture.identity("field-lead", true);
    fixture.store.set_admin(&admin.2, true).unwrap();

    // Seed channels and memberships via CLI helpers
    let bin = env!("CARGO_BIN_EXE_rusty-tak");
    let store_path = fixture.dir.path().join("devices.sqlite");
    let store_arg = store_path.to_str().unwrap();
    for ch in ["ops", "recon"] {
        assert!(
            Command::new(bin)
                .args(["channel", "create", "--store", store_arg, "--name", ch])
                .status()
                .unwrap()
                .success()
        );
    }
    assert!(
        Command::new(bin)
            .args([
                "channel",
                "set",
                "--store",
                store_arg,
                "--name",
                "ops",
                "--id",
                &operator_peer.2,
                "--mode",
                "both",
            ])
            .status()
            .unwrap()
            .success()
    );

    // 1. Seed Data Packages store
    let pkg_store = package::Store::init(&fixture.dir.path().join("packages.sqlite")).unwrap();
    let pkg_zip = build_zip(&[("MANIFEST/manifest.xml", b"<MissionPackageManifest/>")]);
    let pkg_hash = device::identity(&pkg_zip);
    let boundary = "rustytakboundary";
    let mut multipart_body = Vec::new();
    multipart_body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"assetfile\"; filename=\"team-overlay.zip\"\r\nContent-Type: application/zip\r\n\r\n"
        )
        .as_bytes(),
    );
    multipart_body.extend_from_slice(&pkg_zip);
    multipart_body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let upload_resp = pkg_store.handle(
        &fixture.store,
        Some(operator_peer.0.der()),
        "https://localhost:8443",
        package::Request {
            method: "POST",
            target: "/Marti/sync/missionupload?channel=ops&creatorUid=UID-LEAD-01",
            content_type: &format!("multipart/form-data; boundary={boundary}"),
            content_length: multipart_body.len(),
            body: &mut &multipart_body[..],
        },
    );
    assert_eq!(upload_resp.status, 200);

    // 2. Seed Missions (in device store) with a mission, subscriber, package content, and marker UID
    let missions = Missions::init(fixture.store.clone())
        .unwrap()
        .with_packages(Some(pkg_store.clone()));
    missions
        .bind_identity(&operator_peer.2, "UID-LEAD-01", "field-lead")
        .unwrap();
    let create_mission = missions.handle(Request {
        method: "PUT".into(),
        target: "/Marti/api/missions/alpha-ops?creatorUid=UID-LEAD-01&group=ops&description=North+sector+sync".into(),
        headers: vec![],
        body: vec![],
        verified_client_leaf: Some(operator_peer.0.der().to_vec()),
    });
    assert_eq!(create_mission.status, 201);
    let mission_token = parse_json(&create_mission.body)["data"][0]["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(mission_token.len(), 64);

    // Observe a marker and attach both the marker UID and uploaded package hash to alpha-ops
    let marker_xml = b"<event version=\"2.0\" uid=\"MKR-CP-1\" type=\"b-m-p-s-m\" time=\"2026-12-17T12:00:00Z\" start=\"2026-12-17T12:00:00Z\" stale=\"2026-12-17T13:00:00Z\" how=\"h-g-i-g-o\"><point lat=\"35.01\" lon=\"-109.98\" hae=\"0\" ce=\"0\" le=\"0\"/><detail><contact callsign=\"CHECKPOINT-1\"/></detail></event>";
    missions.observe(operator_peer.0.der(), marker_xml).unwrap();
    let attach_resp = missions.handle(Request {
        method: "PUT".into(),
        target: "/Marti/api/missions/alpha-ops/contents?creatorUid=UID-LEAD-01".into(),
        headers: vec![("content-type".into(), "application/json".into())],
        body: serde_json::to_vec(&json!({
            "hashes": [pkg_hash],
            "uids": ["MKR-CP-1"],
        }))
        .unwrap(),
        verified_client_leaf: Some(operator_peer.0.der().to_vec()),
    });
    assert_eq!(attach_resp.status, 200);

    // 3. Seed Device Profiles store with a real ZIP profile
    let prof_store = profile::Store::init(&fixture.dir.path().join("profiles.sqlite")).unwrap();
    let prof_zip = build_zip(&[
        ("manifest/manifest.xml", b"<MissionPackageManifest/>"),
        ("prefs/tak.pref", b"<preferences/>"),
    ]);
    let prof_hash = device::identity(&prof_zip);
    prof_store
        .assign(
            &fixture.store,
            &operator_peer.2,
            "north-field-kit",
            &prof_zip,
        )
        .unwrap();

    // 4. Seed Plugins store with a valid minimal APK ZIP + PNG icon
    let plug_store = plugin::Store::init(&fixture.dir.path().join("plugins.sqlite")).unwrap();
    let apk_zip = build_zip(&[
        ("AndroidManifest.xml", b"manifest"),
        ("classes.dex", b"dex"),
    ]);
    let apk_hash = device::identity(&apk_zip);
    let png_icon = b"\x89PNG\r\n\x1a\nfake-png-body";
    let plug_meta = json!({
        "repository": "5.5.1",
        "channel": "ops",
        "package": "com.atakmap.android.mesh.plugin",
        "filename": "mesh-plugin.apk",
        "name": "Mesh Relay Plugin",
        "version": "2.4.0",
        "revision": 24,
        "min_sdk": 26,
        "description": "Local mesh telemetry bridge",
        "tak_prerequisite": "com.atakmap.app@5.5.1.CIV",
        "sha256": apk_hash,
    });
    plug_store.publish(&plug_meta, &apk_zip, png_icon).unwrap();

    // Start BrowserMap wired with all 4 optional stores
    let addr = fixture.start_map_configured(
        Monitor::default(),
        Some(missions),
        Some(pkg_store),
        Some(prof_store),
        Some(plug_store),
    );
    let admin_cfg = fixture.client_config(Some(&admin));
    let viewer = fixture.identity("viewer", true);
    let viewer_cfg = fixture.client_config(Some(&viewer));
    let ok_headers = [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ];

    // Check /status counts reflect all 4 configured stores
    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/status",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let stat = parse_json(&body);
    for key in ["missions", "packages", "profiles", "plugins"] {
        assert_eq!(stat["counts"][key]["configured"], true, "{key}");
        assert_eq!(stat["counts"][key]["total"], 1, "{key}");
    }

    // Verify Missions GET + zero bearer-token / raw XML leakage
    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/missions",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let body_text = String::from_utf8(body.clone()).unwrap();
    assert!(
        !body_text.contains(&mission_token),
        "mission bearer token must never be exposed"
    );
    assert!(!body_text.contains("<event"));
    let missions_json = parse_json(&body);
    assert_eq!(missions_json["configured"], true);
    assert_eq!(missions_json["missions"].as_array().unwrap().len(), 1);
    let m = &missions_json["missions"][0];
    assert_eq!(m["name"], "alpha-ops");
    assert_eq!(m["channel"], "ops");
    assert_eq!(m["description"], "North sector sync");
    assert_eq!(m["subscriptionCount"], 1);
    assert_eq!(m["contentCount"], 2);

    // Mission channel bind: unknown field -> 400, unknown channel -> 404, valid -> 200
    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "PUT",
        "/map/api/admin/missions/alpha-ops/channel",
        &ok_headers,
        br#"{"channel":"recon","unexpected":1}"#,
    );
    assert_eq!(status, 400);

    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "PUT",
        "/map/api/admin/missions/alpha-ops/channel",
        &ok_headers,
        br#"{"channel":"nonexistent"}"#,
    );
    assert_eq!(status, 404);

    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "PUT",
        "/map/api/admin/missions/alpha-ops/channel",
        &ok_headers,
        br#"{"channel":"recon"}"#,
    );
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body)["channel"], "recon");

    // Re-fetch missions and confirm channel changed to "recon"
    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/missions",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body)["missions"][0]["channel"], "recon");

    // Verify Data Packages GET
    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/packages",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let pkgs_json = parse_json(&body);
    assert_eq!(pkgs_json["configured"], true);
    assert_eq!(pkgs_json["packages"].as_array().unwrap().len(), 1);
    assert_eq!(pkgs_json["packages"][0]["hash"], pkg_hash);
    assert_eq!(pkgs_json["packages"][0]["filename"], "team-overlay.zip");
    assert_eq!(pkgs_json["packages"][0]["channel"], "ops");
    assert_eq!(pkgs_json["packages"][0]["creator"], "UID-LEAD-01");
    assert_eq!(pkgs_json["packages"][0]["sizeBytes"], pkg_zip.len() as i64);

    // Verify Device Profiles GET
    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/profiles",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let profs_json = parse_json(&body);
    assert_eq!(profs_json["configured"], true);
    assert_eq!(profs_json["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(profs_json["profiles"][0]["name"], "north-field-kit");
    assert_eq!(profs_json["profiles"][0]["identity"], operator_peer.2);
    assert_eq!(profs_json["profiles"][0]["sha256"], prof_hash);
    assert_eq!(profs_json["profiles"][0]["channel"], "ops");
    assert_eq!(profs_json["profiles"][0]["fileCount"], 2);
    assert_eq!(
        profs_json["profiles"][0]["files"],
        json!(["manifest/manifest.xml", "prefs/tak.pref"])
    );

    // Verify Plugins GET
    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/plugins",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let plugs_json = parse_json(&body);
    assert_eq!(plugs_json["configured"], true);
    assert_eq!(plugs_json["plugins"].as_array().unwrap().len(), 1);
    assert_eq!(
        plugs_json["plugins"][0]["package"],
        "com.atakmap.android.mesh.plugin"
    );
    assert_eq!(plugs_json["plugins"][0]["version"], "2.4.0");
    assert_eq!(plugs_json["plugins"][0]["hash"], apk_hash);
    assert_eq!(plugs_json["plugins"][0]["channel"], "ops");
    assert_eq!(plugs_json["plugins"][0]["sizeBytes"], apk_zip.len() as i64);

    // Trigger a sensitive enrollment grant creation and a forbidden viewer access to test Audit Log
    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/enrollments",
        &ok_headers,
        br#"{"name":"audit-secret-kit","ttlSeconds":3600}"#,
    );
    assert_eq!(status, 201);
    let enrollment_secret = parse_json(&body)["secret"].as_str().unwrap().to_owned();

    let (status, _, _) = https_request(addr, viewer_cfg, "GET", "/map/api/admin/audit", &[], b"");
    assert_eq!(status, 403);

    // Query Audit Log: newest first, no self-poll flood, filters work, zero secrets/PEMs
    let (status, head, body1) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/audit?limit=50",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(head.contains("Cache-Control: no-store"));
    let audit1_text = String::from_utf8(body1.clone()).unwrap();
    assert!(!audit1_text.contains(&enrollment_secret));
    assert!(!audit1_text.contains(&mission_token));
    assert!(!audit1_text.contains("BEGIN CERTIFICATE"));
    assert!(!audit1_text.contains("<event"));
    let audit1 = parse_json(&body1);
    let entries1 = audit1["entries"].as_array().unwrap();
    assert!(!entries1.is_empty());
    // Verify strictly descending sequence numbers (newest first) and no self-poll audit_read entries
    for pair in entries1.windows(2) {
        assert!(pair[0]["seq"].as_u64().unwrap() > pair[1]["seq"].as_u64().unwrap());
    }
    assert!(entries1.iter().all(|e| e["event"] != "operator_audit_read"));
    assert_eq!(audit1["capacity"], 500);

    // Repeated GET /map/api/admin/audit must NOT emit operator_audit_read into the ring buffer
    let (status, _, body2) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/audit?event=operator_audit_read",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body2)["entries"].as_array().unwrap().len(), 0);

    // Filter by event=operator_mission_channel&outcome=committed&limit=5
    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/audit?event=operator_mission_channel&outcome=committed&limit=5",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let filtered = parse_json(&body);
    let filtered_entries = filtered["entries"].as_array().unwrap();
    assert!(!filtered_entries.is_empty());
    assert!(filtered_entries.len() <= 5);
    assert!(
        filtered_entries
            .iter()
            .all(|e| e["event"] == "operator_mission_channel" && e["outcome"] == "committed")
    );

    // Filter by outcome=forbidden captures the viewer's denied audit access
    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/audit?event=operator_access&outcome=forbidden&actor=peer",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let forbidden_entries = parse_json(&body)["entries"].as_array().unwrap().clone();
    assert!(!forbidden_entries.is_empty());
    assert!(forbidden_entries.iter().all(|e| {
        e["event"] == "operator_access" && e["outcome"] == "forbidden" && e["actor"] == "peer"
    }));

    // Reject invalid audit query parameters (400)
    for bad_query in [
        "/map/api/admin/audit?limit=0",
        "/map/api/admin/audit?limit=201",
        "/map/api/admin/audit?limit=abc",
        "/map/api/admin/audit?unknown=1",
    ] {
        let (status, _, _) = https_request(addr, admin_cfg.clone(), "GET", bad_query, &[], b"");
        assert_eq!(status, 400, "{bad_query}");
    }
}

#[test]
fn stage2_admin_reads_do_not_evict_audit_ring_and_corrupt_optional_stores_fail_closed() {
    let fixture = Fixture::new();
    let admin = fixture.identity("admin", true);
    fixture.store.set_admin(&admin.2, true).unwrap();

    let pkg_path = fixture.dir.path().join("packages.sqlite");
    let prof_path = fixture.dir.path().join("profiles.sqlite");
    let plug_path = fixture.dir.path().join("plugins.sqlite");
    let missions = Missions::init(fixture.store.clone()).unwrap();
    let pkg_store = package::Store::init(&pkg_path).unwrap();
    let prof_store = profile::Store::init(&prof_path).unwrap();
    let plug_store = plugin::Store::init(&plug_path).unwrap();

    let addr = fixture.start_map_configured(
        Monitor::default(),
        Some(missions),
        Some(pkg_store),
        Some(prof_store),
        Some(plug_store),
    );
    let admin_cfg = fixture.client_config(Some(&admin));
    let ok_headers = [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ];

    // Seed a real mutation event so we can prove it stays in the ring buffer across many GET polls
    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/channels",
        &ok_headers,
        br#"{"name":"poll-check"}"#,
    );
    assert_eq!(status, 201);

    // 1. Repeated GET admin reads across all endpoints must NOT push operator_read into /audit
    let read_paths = [
        "/map/api/admin/status",
        "/map/api/admin/devices",
        "/map/api/admin/channels",
        "/map/api/admin/enrollments",
        "/map/api/admin/missions",
        "/map/api/admin/packages",
        "/map/api/admin/profiles",
        "/map/api/admin/plugins",
        "/map/api/admin/audit?limit=50",
    ];
    for _ in 0..3 {
        for path in &read_paths {
            let (status, _, _) = https_request(addr, admin_cfg.clone(), "GET", path, &[], b"");
            assert_eq!(status, 200, "{path}");
        }
    }

    for unbuffered_event in ["operator_read", "operator_audit_read"] {
        let (status, _, body) = https_request(
            addr,
            admin_cfg.clone(),
            "GET",
            &format!("/map/api/admin/audit?event={unbuffered_event}&limit=200"),
            &[],
            b"",
        );
        assert_eq!(status, 200);
        assert_eq!(
            parse_json(&body)["entries"].as_array().unwrap().len(),
            0,
            "{unbuffered_event} must not be buffered in the audit ring"
        );
    }

    // Real mutation events remain queryable in the ring buffer
    let (status, _, body) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/audit?event=operator_channel_create&outcome=committed",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(!parse_json(&body)["entries"].as_array().unwrap().is_empty());

    // 2. Corrupting/deleting a configured optional store fails closed with 503
    let pkg_backup = fs::read(&pkg_path).unwrap();
    fs::write(&pkg_path, b"not-a-valid-sqlite-db").unwrap();
    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/packages",
        &[],
        b"",
    );
    assert_eq!(
        status, 503,
        "corrupt package store must fail closed with 503"
    );
    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/status",
        &[],
        b"",
    );
    assert_eq!(
        status, 503,
        "/status must fail closed with 503 when configured package store is corrupt"
    );
    fs::write(&pkg_path, &pkg_backup).unwrap();

    let prof_backup = fs::read(&prof_path).unwrap();
    fs::remove_file(&prof_path).unwrap();
    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/profiles",
        &[],
        b"",
    );
    assert_eq!(
        status, 503,
        "deleted profile store must fail closed with 503"
    );
    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/status",
        &[],
        b"",
    );
    assert_eq!(
        status, 503,
        "/status must fail closed with 503 when configured profile store is missing"
    );
    fs::write(&prof_path, &prof_backup).unwrap();

    fs::write(&plug_path, b"corrupt-plugin-db").unwrap();
    let (status, _, _) = https_request(
        addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/plugins",
        &[],
        b"",
    );
    assert_eq!(
        status, 503,
        "corrupt plugin store must fail closed with 503"
    );
    let (status, _, _) = https_request(addr, admin_cfg, "GET", "/map/api/admin/status", &[], b"");
    assert_eq!(
        status, 503,
        "/status must fail closed with 503 when configured plugin store is corrupt"
    );
}
