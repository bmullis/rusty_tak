//! Integration tests for RT-37 (Wave 2 — S6 Exercise Admin Operations).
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
    monitor::Monitor,
    relay::SessionRegistry,
    server,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read, Write},
    net::{SocketAddr, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zip::ZipArchive;

/// Serializes tests in this integration binary that mutate or inspect the
/// process-global in-memory `audit` ring buffer so parallel execution cannot
/// interleave or evict records across test cases.
static AUDIT_RING_LOCK: Mutex<()> = Mutex::new(());

struct Fixture {
    dir: tempfile::TempDir,
    root: Certificate,
    issuer: Issuer<'static, KeyPair>,
    store: device::Store,
}

fn leaf_with_validity(
    issuer: &Issuer<'_, KeyPair>,
    server: bool,
    not_before: OffsetDateTime,
    not_after: OffsetDateTime,
) -> (Certificate, KeyPair) {
    let mut params = CertificateParams::new(vec!["localhost".into()]).unwrap();
    params.not_before = not_before;
    params.not_after = not_after;
    params.extended_key_usages = vec![if server {
        ExtendedKeyUsagePurpose::ServerAuth
    } else {
        ExtendedKeyUsagePurpose::ClientAuth
    }];
    let key = KeyPair::generate().unwrap();
    (params.signed_by(&key, issuer).unwrap(), key)
}

fn leaf(issuer: &Issuer<'_, KeyPair>, server: bool) -> (Certificate, KeyPair) {
    let now = OffsetDateTime::now_utc();
    leaf_with_validity(
        issuer,
        server,
        now - time::Duration::minutes(5),
        now + time::Duration::days(30),
    )
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let now = OffsetDateTime::now_utc();
        params.not_before = now - time::Duration::days(2);
        params.not_after = now + time::Duration::days(365);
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
        let builder = ClientConfig::builder_with_provider(listener::crypto_provider())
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

    fn start_map(&self, monitor: Monitor, sessions: SessionRegistry) -> SocketAddr {
        let ca_pem = fs::read(self.dir.path().join("ca.pem")).unwrap();
        let map = Arc::new(
            BrowserMap::open(
                rusty_tak::store_registry::StoreRegistry::from_devices(self.store.clone()),
                &self.dir.path().join("assets"),
                None,
                None,
            )
            .unwrap()
            .with_monitor(monitor)
            .with_sessions(sessions)
            .with_ca_pem(ca_pem),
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
    if !body.is_empty() || matches!(method, "POST" | "PUT" | "DELETE") {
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
fn live_sessions_list_and_force_disconnect_preserves_cert_and_allows_reconnect() {
    let _audit_guard = AUDIT_RING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let admin = fixture.identity("admin", true);
    let viewer = fixture.identity("viewer", true);
    fixture.store.set_admin(&admin.2, true).unwrap();

    let (peer_cert, peer_key) = leaf(&fixture.issuer, false);
    let peer_id = fixture
        .store
        .register_local_user("ranger-unit", &peer_cert.pem())
        .unwrap();
    let peer = (peer_cert, peer_key, peer_id.clone());

    let monitor = Monitor::default();
    let sessions = SessionRegistry::default();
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
    let cot_sessions = sessions.clone();
    let cot_store = fixture.store.clone();
    let cot_thread = thread::spawn(move || {
        let _ = server::serve(
            server::ServeConfig::new(cot_listener, cot_tls, cot_stop)
                .with_policy(Some(cot_store))
                .with_monitor(cot_monitor)
                .with_sessions(Some(cot_sessions)),
        );
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    while !monitor.snapshot().ready && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(monitor.snapshot().ready);

    let map_addr = fixture.start_map(monitor.clone(), sessions.clone());
    let admin_cfg = fixture.client_config(Some(&admin));
    let viewer_cfg = fixture.client_config(Some(&viewer));
    let anon_cfg = fixture.client_config(None);
    let ok_headers = [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ];

    // Create channel "ops" and grant peer both
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/channels",
        &ok_headers,
        br#"{"name":"ops"}"#,
    );
    assert_eq!(status, 201);
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "PUT",
        "/map/api/admin/channels/ops/grants",
        &ok_headers,
        &serde_json::to_vec(&json!({ "id": peer_id, "mode": "both" })).unwrap(),
    );
    assert_eq!(status, 200);

    // Auth boundaries on sessions endpoints
    assert_eq!(
        https_request(
            map_addr,
            anon_cfg.clone(),
            "GET",
            "/map/api/admin/sessions",
            &[],
            b""
        )
        .0,
        401
    );
    assert_eq!(
        https_request(
            map_addr,
            viewer_cfg.clone(),
            "GET",
            "/map/api/admin/sessions",
            &[],
            b""
        )
        .0,
        403
    );

    // Connect peer over mTLS CoT and send an event with callsign + heartbeat barrier
    let connect_peer = || {
        let sock = TcpStream::connect(cot_addr).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        sock.set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let conn = ClientConnection::new(
            fixture.client_config(Some(&peer)),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap();
        let mut stream = StreamOwned::new(conn, sock);
        let now = OffsetDateTime::now_utc();
        let time_z = now.format(&Rfc3339).unwrap();
        let stale_z = (now + time::Duration::minutes(2)).format(&Rfc3339).unwrap();
        let event = format!(
            r#"<event version="2.0" uid="RANGER-7-UID" type="a-f-G" time="{time_z}" start="{time_z}" stale="{stale_z}" how="m-g"><point lat="35.0" lon="-109.9" hae="0" ce="10" le="10"/><detail><contact callsign="RANGER-7"/></detail></event>"#
        );
        let ping = b"<event version=\"2.0\" uid=\"ping\" type=\"t-x-c-t\"/>";
        stream.write_all(event.as_bytes()).unwrap();
        stream.write_all(ping).unwrap();
        stream.flush().unwrap();
        let mut echo = vec![0u8; ping.len()];
        stream.read_exact(&mut echo).unwrap();
        assert_eq!(echo.as_slice(), ping.as_slice());
        stream
    };

    let mut cot_stream = connect_peer();

    let (status, head, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/sessions",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(head.contains("Cache-Control: no-store"));
    let list = parse_json(&body);
    let sess_arr = list["sessions"].as_array().unwrap();
    assert_eq!(sess_arr.len(), 1);
    let sess = &sess_arr[0];
    let session_id = sess["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(sess["deviceId"], peer_id);
    assert_eq!(sess["deviceName"], "ranger-unit");
    assert_eq!(sess["callsign"], "RANGER-7");
    assert_eq!(sess["encoding"], "xml");
    assert!(sess["connectedAt"].as_str().unwrap().ends_with('Z'));
    assert!(sess["lastActivityAt"].as_str().unwrap().ends_with('Z'));
    assert_eq!(sess["channels"], json!(["ops"]));

    // Strict unknown JSON field rejection + CSRF check on disconnect
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        &format!("/map/api/admin/sessions/{session_id}/disconnect"),
        &ok_headers,
        br#"{"unexpected":true}"#,
    );
    assert_eq!(status, 400);
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        &format!("/map/api/admin/sessions/{session_id}/disconnect"),
        &[("Content-Type", "application/json")],
        b"{}",
    );
    assert_eq!(status, 403);

    // Force-disconnect with {} succeeds, closes live TCP/TLS stream, and does NOT disable device
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        &format!("/map/api/admin/sessions/{session_id}/disconnect"),
        &ok_headers,
        b"{}",
    );
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body)["disconnected"], true);

    // Disconnecting again returns 404
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        &format!("/map/api/admin/sessions/{session_id}/disconnect"),
        &ok_headers,
        b"{}",
    );
    assert_eq!(status, 404);

    // Verify client socket observed disconnect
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
    assert!(closed, "force-disconnect must close the active CoT stream");

    // Device certificate remains enabled and can immediately reconnect!
    assert!(fixture.store.authorize(&peer_id).is_ok());
    let reconnected = connect_peer();
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/sessions",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let list2 = parse_json(&body);
    assert_eq!(list2["sessions"].as_array().unwrap().len(), 1);
    assert_ne!(list2["sessions"][0]["sessionId"], session_id);
    drop(reconnected);

    // Verify buffered session_disconnect audit entry was recorded
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/audit?event=session_disconnect&outcome=disconnected",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let entries = parse_json(&body)["entries"].as_array().unwrap().clone();
    assert!(
        entries.iter().any(|e| e["identity"] == peer_id),
        "expected session_disconnect audit entry for kicked peer: {entries:?}"
    );

    stop.store(true, Ordering::Release);
    let _ = cot_thread.join();
}

#[test]
fn bulk_device_grants_and_status_atomic_transactions_and_self_disable_rollback() {
    let _audit_guard = AUDIT_RING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let admin = fixture.identity("admin", true);
    let d1 = fixture.identity("d1", true);
    let d2 = fixture.identity("d2", true);
    let d3 = fixture.identity("d3", true);
    let viewer = fixture.identity("viewer", true);
    fixture.store.set_admin(&admin.2, true).unwrap();

    let map_addr = fixture.start_map(Monitor::default(), SessionRegistry::default());
    let admin_cfg = fixture.client_config(Some(&admin));
    let viewer_cfg = fixture.client_config(Some(&viewer));
    let ok_headers = [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ];

    // Create channel ops
    assert_eq!(
        https_request(
            map_addr,
            admin_cfg.clone(),
            "POST",
            "/map/api/admin/channels",
            &ok_headers,
            br#"{"name":"ops"}"#,
        )
        .0,
        201
    );

    // Non-admin -> 403; unknown field -> 400; empty deviceIds -> 400; >200 deviceIds -> 400
    assert_eq!(
        https_request(
            map_addr,
            viewer_cfg.clone(),
            "POST",
            "/map/api/admin/devices/bulk-grants",
            &ok_headers,
            &serde_json::to_vec(
                &json!({ "deviceIds": [d1.2], "channel": "ops", "access": "both" })
            )
            .unwrap(),
        )
        .0,
        403
    );
    assert_eq!(
        https_request(
            map_addr,
            admin_cfg.clone(),
            "POST",
            "/map/api/admin/devices/bulk-grants",
            &ok_headers,
            &serde_json::to_vec(&json!({
                "deviceIds": [d1.2],
                "channel": "ops",
                "access": "both",
                "extra": 1
            }))
            .unwrap(),
        )
        .0,
        400
    );
    assert_eq!(
        https_request(
            map_addr,
            admin_cfg.clone(),
            "POST",
            "/map/api/admin/devices/bulk-grants",
            &ok_headers,
            br#"{"deviceIds":[],"channel":"ops","access":"both"}"#,
        )
        .0,
        400
    );
    let too_many: Vec<String> = vec![d1.2.clone(); 201];
    assert_eq!(
        https_request(
            map_addr,
            admin_cfg.clone(),
            "POST",
            "/map/api/admin/devices/bulk-grants",
            &ok_headers,
            &serde_json::to_vec(
                &json!({ "deviceIds": too_many, "channel": "ops", "access": "both" })
            )
            .unwrap(),
        )
        .0,
        400
    );

    // Atomic rollback: one valid ID + one unknown 64-hex ID must fail (404) and grant NEITHER
    let unknown_id = "0".repeat(64);
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/devices/bulk-grants",
        &ok_headers,
        &serde_json::to_vec(&json!({
            "deviceIds": [d1.2, unknown_id],
            "channel": "ops",
            "access": "both"
        }))
        .unwrap(),
    );
    assert_eq!(status, 404);
    assert!(!fixture.store.can_relay(&d1.2, &d1.2).unwrap());

    // Valid bulk grant succeeds atomically
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/devices/bulk-grants",
        &ok_headers,
        &serde_json::to_vec(&json!({
            "deviceIds": [d1.2, d2.2],
            "channel": "ops",
            "access": "both"
        }))
        .unwrap(),
    );
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body)["updatedCount"], 2);
    assert!(fixture.store.can_relay(&d1.2, &d2.2).unwrap());

    // Bulk status self-disable safeguard: including admin's own ID returns 409 & rolls back d1!
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/devices/bulk-status",
        &ok_headers,
        &serde_json::to_vec(&json!({
            "deviceIds": [d1.2, admin.2],
            "enabled": false
        }))
        .unwrap(),
    );
    assert_eq!(status, 409);
    assert!(fixture.store.authorize(&d1.2).is_ok());
    assert!(fixture.store.is_admin(&admin.2).unwrap());

    // Bulk status sibling-cascade self-disable safeguard: enroll two sibling certs under one scope,
    // promote sibling1 to admin, then try bulk-disabling [d3, sibling2] as sibling1 -> 409 + full rollback!
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/enrollments",
        &ok_headers,
        br#"{"name":"shared-admin-scope","uid":"ADMIN-SHARED","ttlSeconds":3600}"#,
    );
    assert_eq!(status, 201);
    let scope_secret = parse_json(&body)["secret"].as_str().unwrap().to_owned();
    let enrollment = Enrollment::new(
        fixture.store.clone(),
        &fixture.dir.path().join("ca.pem"),
        &fixture.dir.path().join("ca.key"),
    )
    .unwrap();
    let enroll_one = || {
        let mut csr_params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, "shared-admin-scope");
        csr_params.distinguished_name = dn;
        let key = KeyPair::generate().unwrap();
        let csr = csr_params.serialize_request(&key).unwrap();
        let basic = STANDARD.encode(format!("shared-admin-scope:{scope_secret}"));
        let resp = enrollment.handle(Request {
            method: "POST".into(),
            target: "/Marti/api/tls/signClient/v2?clientUid=ADMIN-SHARED".into(),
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
    let (sib1_der, sib1_key, sib1_id) = enroll_one();
    let (_sib2_der, _sib2_key, sib2_id) = enroll_one();
    fixture.store.set_admin(&sib1_id, true).unwrap();

    let mut roots = RootCertStore::empty();
    roots.add(fixture.root.der().clone()).unwrap();
    let sib1_cfg = Arc::new(
        ClientConfig::builder_with_provider(listener::crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_client_auth_cert(
                vec![sib1_der.into()],
                PrivatePkcs8KeyDer::from(sib1_key.serialize_der()).into(),
            )
            .unwrap(),
    );
    let (status, _, _) = https_request(
        map_addr,
        sib1_cfg,
        "POST",
        "/map/api/admin/devices/bulk-status",
        &ok_headers,
        &serde_json::to_vec(&json!({
            "deviceIds": [d3.2, sib2_id],
            "enabled": false
        }))
        .unwrap(),
    );
    assert_eq!(status, 409);
    assert!(
        fixture.store.authorize(&d3.2).is_ok(),
        "sibling cascade 409 must roll back d3"
    );
    assert!(fixture.store.is_admin(&sib1_id).unwrap());

    // Valid bulk disable disables both d1 and d2 atomically
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/devices/bulk-status",
        &ok_headers,
        &serde_json::to_vec(&json!({
            "deviceIds": [d1.2, d2.2],
            "enabled": false
        }))
        .unwrap(),
    );
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body)["updatedCount"], 2);
    assert!(fixture.store.authorize(&d1.2).is_err());
    assert!(fixture.store.authorize(&d2.2).is_err());
}

#[test]
fn channel_templates_batch_enrollment_and_atak_onboarding_zip() {
    let _audit_guard = AUDIT_RING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let admin = fixture.identity("admin", true);
    fixture.store.set_admin(&admin.2, true).unwrap();

    let map_addr = fixture.start_map(Monitor::default(), SessionRegistry::default());
    let admin_cfg = fixture.client_config(Some(&admin));
    let ok_headers = [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ];

    for ch in ["ops", "recon"] {
        assert_eq!(
            https_request(
                map_addr,
                admin_cfg.clone(),
                "POST",
                "/map/api/admin/channels",
                &ok_headers,
                &serde_json::to_vec(&json!({ "name": ch })).unwrap(),
            )
            .0,
            201
        );
    }

    // Create reusable channel template
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/enrollment-templates",
        &ok_headers,
        &serde_json::to_vec(&json!({
            "name": "platoon-a",
            "channels": [
                { "channel": "ops", "access": "both" },
                { "channel": "recon", "access": "receive" }
            ]
        }))
        .unwrap(),
    );
    assert_eq!(status, 201);
    assert_eq!(parse_json(&body)["name"], "platoon-a");

    // Duplicate template -> 409; unknown channel -> 404; unknown field -> 400
    assert_eq!(
        https_request(
            map_addr,
            admin_cfg.clone(),
            "POST",
            "/map/api/admin/enrollment-templates",
            &ok_headers,
            br#"{"name":"platoon-a","channels":[{"channel":"ops","access":"both"}]}"#,
        )
        .0,
        409
    );
    assert_eq!(
        https_request(
            map_addr,
            admin_cfg.clone(),
            "POST",
            "/map/api/admin/enrollment-templates",
            &ok_headers,
            br#"{"name":"bad-ch","channels":[{"channel":"missing","access":"both"}]}"#,
        )
        .0,
        404
    );
    assert_eq!(
        https_request(
            map_addr,
            admin_cfg.clone(),
            "POST",
            "/map/api/admin/enrollment-templates",
            &ok_headers,
            br#"{"name":"bad-extra","channels":[{"channel":"ops","access":"both"}],"extra":true}"#,
        )
        .0,
        400
    );

    // List templates
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/enrollment-templates",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body)["templates"].as_array().unwrap().len(), 1);

    // Batch enrollment using templateName
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/enrollments/batch",
        &ok_headers,
        &serde_json::to_vec(&json!({
            "templateName": "platoon-a",
            "grants": [
                { "name": "squad-01", "uid": "UID-SQ-01", "ttlSeconds": 3600 },
                { "name": "squad-02", "ttlSeconds": 7200 },
                { "name": "squad-03", "uid": "UID-SQ-03", "ttlSeconds": 86400 }
            ]
        }))
        .unwrap(),
    );
    assert_eq!(status, 201);
    let batch = parse_json(&body);
    let grants = batch["grants"].as_array().unwrap();
    assert_eq!(grants.len(), 3);
    let secret1 = grants[0]["secret"].as_str().unwrap().to_owned();
    assert_eq!(secret1.len(), 64);
    assert_ne!(secret1, grants[1]["secret"].as_str().unwrap());
    assert_eq!(grants[0]["channels"], json!(["ops", "recon"]));

    // Atomic batch rollback on collision: squad-new + squad-01 must fail 409 and leave squad-new absent!
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/enrollments/batch",
        &ok_headers,
        &serde_json::to_vec(&json!({
            "grants": [
                { "name": "squad-new", "ttlSeconds": 3600 },
                { "name": "squad-01", "ttlSeconds": 3600 }
            ]
        }))
        .unwrap(),
    );
    assert_eq!(status, 409);

    // GET enrollments never leaks secrets and does not contain rolled-back squad-new
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/enrollments",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let text = String::from_utf8(body.clone()).unwrap();
    assert!(!text.contains(&secret1));
    assert!(!text.contains("squad-new"));
    assert_eq!(
        parse_json(&body)["enrollments"].as_array().unwrap().len(),
        3
    );

    // Enroll a certificate with squad-01's one-time secret: must auto-receive ops(both) + recon(receive) and NEVER admin!
    let enrollment = Enrollment::new(
        fixture.store.clone(),
        &fixture.dir.path().join("ca.pem"),
        &fixture.dir.path().join("ca.key"),
    )
    .unwrap();
    let mut csr_params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "squad-01");
    csr_params.distinguished_name = dn;
    let key = KeyPair::generate().unwrap();
    let csr = csr_params.serialize_request(&key).unwrap();
    let basic = STANDARD.encode(format!("squad-01:{secret1}"));
    let resp = enrollment.handle(Request {
        method: "POST".into(),
        target: "/Marti/api/tls/signClient/v2?clientUid=UID-SQ-01".into(),
        headers: vec![
            ("authorization".into(), format!("Basic {basic}")),
            ("accept".into(), "application/json".into()),
        ],
        body: csr.pem().unwrap().into_bytes(),
        verified_client_leaf: None,
    });
    assert_eq!(resp.status, 200);
    let signed_der = STANDARD
        .decode(parse_json(&resp.body)["signedCert"].as_str().unwrap())
        .unwrap();
    let enrolled_id = device::identity(&signed_der);
    assert!(fixture.store.authorize(&enrolled_id).is_ok());
    assert!(!fixture.store.is_admin(&enrolled_id).unwrap());
    // Verify template channel grants were automatically applied to the enrolled cert!
    assert!(fixture.store.can_relay(&enrolled_id, &enrolled_id).unwrap());
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/devices",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let enrolled_dev = parse_json(&body)["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == enrolled_id)
        .unwrap()
        .clone();
    assert_eq!(
        enrolled_dev["grants"],
        json!([
            { "channel": "ops", "mode": "both" },
            { "channel": "recon", "mode": "receive" }
        ])
    );
    assert!(enrolled_dev["expiresAt"].as_i64().is_some());
    assert_eq!(enrolled_dev["expiryStatus"], "ok");

    // Delete template cleanly
    assert_eq!(
        https_request(
            map_addr,
            admin_cfg.clone(),
            "DELETE",
            "/map/api/admin/enrollment-templates/platoon-a",
            &ok_headers,
            b"{}",
        )
        .0,
        200
    );
    assert_eq!(
        https_request(
            map_addr,
            admin_cfg.clone(),
            "DELETE",
            "/map/api/admin/enrollment-templates/platoon-a",
            &ok_headers,
            b"{}",
        )
        .0,
        404
    );

    // Post-enrollment profile check: GET returns 204 empty, non-GET returns 404 empty
    let profile_get = enrollment.handle(Request {
        method: "GET".into(),
        target: "/Marti/api/tls/profile/enrollment?clientUid=UID-SQ-01".into(),
        headers: Vec::new(),
        body: Vec::new(),
        verified_client_leaf: None,
    });
    assert_eq!(profile_get.status, 204);
    assert!(profile_get.body.is_empty());
    let profile_post = enrollment.handle(Request {
        method: "POST".into(),
        target: "/Marti/api/tls/profile/enrollment?clientUid=UID-SQ-01".into(),
        headers: Vec::new(),
        body: Vec::new(),
        verified_client_leaf: None,
    });
    assert_eq!(profile_post.status, 404);
    assert!(profile_post.body.is_empty());

    // Generate ATAK onboarding ZIP in memory (omitting enrollmentPort to verify 8446 default)
    let (status, head, zip_bytes) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/enrollments/package",
        &ok_headers,
        br#"{"name":"exercise-alpha","host":"tak.example.test","port":8089}"#,
    );
    assert_eq!(status, 200);
    assert!(head.contains("Content-Type: application/zip"));
    assert!(head.contains("Cache-Control: no-store"));
    assert!(head.contains("rusty-tak-exercise-alpha-onboarding.zip"));

    let mut archive = ZipArchive::new(Cursor::new(zip_bytes)).unwrap();
    assert_eq!(archive.len(), 3);
    let entry_names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().name().unwrap().into_owned())
        .collect();
    assert_eq!(
        entry_names,
        vec![
            "MANIFEST/manifest.xml",
            "rusty-tak-exercise-alpha/truststore-exercise-alpha.p12",
            "rusty-tak-exercise-alpha/preference.pref",
        ]
    );

    let mut manifest = String::new();
    archive
        .by_name("MANIFEST/manifest.xml")
        .unwrap()
        .read_to_string(&mut manifest)
        .unwrap();
    assert!(manifest.contains("MissionPackageManifest"));
    let p12_pos = manifest
        .find("rusty-tak-exercise-alpha/truststore-exercise-alpha.p12")
        .expect("manifest must list .p12 truststore");
    let pref_pos = manifest
        .find("rusty-tak-exercise-alpha/preference.pref")
        .expect("manifest must list preference.pref");
    assert!(
        p12_pos < pref_pos,
        "manifest must list .p12 truststore BEFORE preference.pref"
    );

    let mut p12_in_zip = Vec::new();
    archive
        .by_name("rusty-tak-exercise-alpha/truststore-exercise-alpha.p12")
        .unwrap()
        .read_to_end(&mut p12_in_zip)
        .unwrap();
    // Verify PKCS#12 DER PFX v3 envelope, embedded CA cert DER, and required OIDs
    assert_eq!(p12_in_zip[0], 0x30, "PKCS#12 must start with DER SEQUENCE");
    assert!(
        p12_in_zip.windows(3).any(|w| w == [0x02, 0x01, 0x03]),
        "PKCS#12 must encode version 3"
    );
    let ca_der = fixture.root.der().as_ref();
    assert!(
        p12_in_zip.windows(ca_der.len()).any(|w| w == ca_der),
        "PKCS#12 must contain exact CA certificate DER"
    );
    // OID 1.2.840.113549.1.9.20 (friendlyName)
    let oid_friendly_name: &[u8] = &[
        0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x09, 0x14,
    ];
    // OID 2.16.840.1.113894.746875.1.1 (Oracle/Java trustedKeyUsage)
    let oid_trusted_key_usage: &[u8] = &[
        0x06, 0x0c, 0x60, 0x86, 0x48, 0x01, 0x86, 0xf9, 0x66, 0xad, 0xca, 0x7b, 0x01, 0x01,
    ];
    // OID 2.5.29.37.0 (anyExtendedKeyUsage)
    let oid_any_eku: &[u8] = &[0x06, 0x04, 0x55, 0x1d, 0x25, 0x00];
    // OID 2.16.840.1.101.3.4.2.1 (id-sha256)
    let oid_sha256: &[u8] = &[
        0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
    ];
    assert!(
        p12_in_zip
            .windows(oid_friendly_name.len())
            .any(|w| w == oid_friendly_name)
    );
    assert!(
        p12_in_zip
            .windows(oid_trusted_key_usage.len())
            .any(|w| w == oid_trusted_key_usage)
    );
    assert!(
        p12_in_zip
            .windows(oid_any_eku.len())
            .any(|w| w == oid_any_eku)
    );
    assert!(
        p12_in_zip
            .windows(oid_sha256.len())
            .any(|w| w == oid_sha256)
    );

    let mut pref = String::new();
    archive
        .by_name("rusty-tak-exercise-alpha/preference.pref")
        .unwrap()
        .read_to_string(&mut pref)
        .unwrap();
    assert!(pref.contains("tak.example.test:8089:ssl"));
    assert!(pref.contains(
        r#"<entry key="caLocation0" class="class java.lang.String">/storage/emulated/0/atak/cert/truststore-exercise-alpha.p12</entry>"#
    ));
    assert!(
        pref.contains(
            r#"<entry key="caPassword0" class="class java.lang.String">atakatak</entry>"#
        )
    );
    assert!(pref.contains(
        r#"<entry key="enrollForCertificateWithTrust0" class="class java.lang.Boolean">true</entry>"#
    ));
    assert!(
        pref.contains(r#"<entry key="useAuth0" class="class java.lang.Boolean">false</entry>"#)
    );
    assert!(pref.contains(
        r#"<entry key="caLocation" class="class java.lang.String">/storage/emulated/0/atak/cert/truststore-exercise-alpha.p12</entry>"#
    ));
    assert!(
        pref.contains(r#"<entry key="caPassword" class="class java.lang.String">atakatak</entry>"#)
    );
    assert!(pref.contains(
        r#"<entry key="enrollForCertificateWithTrust" class="class java.lang.Boolean">true</entry>"#
    ));
    assert!(
        pref.contains(
            r#"<entry key="enrollmentPort" class="class java.lang.Integer">8446</entry>"#
        )
    );
    assert!(!pref.contains(&secret1));

    // Explicit enrollmentPort override still works
    let (status, _, custom_zip_bytes) = https_request(
        map_addr,
        admin_cfg,
        "POST",
        "/map/api/admin/enrollments/package",
        &ok_headers,
        br#"{"name":"exercise-custom","host":"tak.example.test","port":8089,"enrollmentPort":9446}"#,
    );
    assert_eq!(status, 200);
    let mut custom_archive = ZipArchive::new(Cursor::new(custom_zip_bytes)).unwrap();
    let mut custom_pref = String::new();
    custom_archive
        .by_name("rusty-tak-exercise-custom/preference.pref")
        .unwrap()
        .read_to_string(&mut custom_pref)
        .unwrap();
    assert!(
        custom_pref.contains(
            r#"<entry key="enrollmentPort" class="class java.lang.Integer">9446</entry>"#
        )
    );
}

#[test]
fn expiry_radar_tiers_and_backward_compatibility() {
    let _audit_guard = AUDIT_RING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let admin = fixture.identity("admin", true);
    fixture.store.set_admin(&admin.2, true).unwrap();

    let now = OffsetDateTime::now_utc();
    let make_cert = |name: &str, offset: time::Duration| -> String {
        let (cert, _) = leaf_with_validity(
            &fixture.issuer,
            false,
            now - time::Duration::days(2),
            now + offset,
        );
        fixture
            .store
            .register_local_user(name, &cert.pem())
            .unwrap()
    };

    let expired_id = make_cert("cert-expired", -time::Duration::hours(2));
    let soon_24h_id = make_cert("cert-24h", time::Duration::hours(12));
    let soon_7d_id = make_cert("cert-7d", time::Duration::days(3));
    let ok_id = make_cert("cert-ok", time::Duration::days(30));

    // Simulate a legacy v2/v3 device inserted without a device_certificates row -> expiryStatus: "unknown"
    let legacy_id = "a".repeat(64);
    {
        let db = rusqlite::Connection::open(fixture.dir.path().join("devices.sqlite")).unwrap();
        db.execute(
            "INSERT INTO devices(id, enabled) VALUES (?1, 1)",
            [&legacy_id],
        )
        .unwrap();
    }

    let map_addr = fixture.start_map(Monitor::default(), SessionRegistry::default());
    let admin_cfg = fixture.client_config(Some(&admin));
    let ok_headers = [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ];

    // Create enrollment scopes across tiers
    for (name, ttl) in [
        ("enr-24h", 3600i64),
        ("enr-7d", 3 * 86_400),
        ("enr-ok", 30 * 86_400),
    ] {
        assert_eq!(
            https_request(
                map_addr,
                admin_cfg.clone(),
                "POST",
                "/map/api/admin/enrollments",
                &ok_headers,
                &serde_json::to_vec(&json!({ "name": name, "ttlSeconds": ttl })).unwrap(),
            )
            .0,
            201
        );
    }
    // Insert one expired enrollment scope directly to test expired radar bucket
    {
        let db = rusqlite::Connection::open(fixture.dir.path().join("devices.sqlite")).unwrap();
        db.execute(
            "INSERT INTO enrollment_scopes(name, uid, salt, verifier, expires, enabled) VALUES ('enr-expired', 'UID-EXP', X'00', X'00', ?1, 1)",
            [now.unix_timestamp() - 600],
        )
        .unwrap();
    }

    // Verify per-device expiryStatus
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/devices",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let devices = parse_json(&body)["devices"].as_array().unwrap().clone();
    let status_of = |id: &str| {
        devices.iter().find(|d| d["id"] == id).unwrap()["expiryStatus"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(status_of(&expired_id), "expired");
    assert_eq!(status_of(&soon_24h_id), "within_24h");
    assert_eq!(status_of(&soon_7d_id), "within_7d");
    assert_eq!(status_of(&ok_id), "ok");
    assert_eq!(status_of(&legacy_id), "unknown");
    assert!(devices.iter().find(|d| d["id"] == legacy_id).unwrap()["expiresAt"].is_null());

    // Verify per-enrollment expiryStatus
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/enrollments",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let enrollments = parse_json(&body)["enrollments"].as_array().unwrap().clone();
    let enr_status = |name: &str| {
        enrollments.iter().find(|e| e["name"] == name).unwrap()["expiryStatus"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(enr_status("enr-expired"), "expired");
    assert_eq!(enr_status("enr-24h"), "within_24h");
    assert_eq!(enr_status("enr-7d"), "within_7d");
    assert_eq!(enr_status("enr-ok"), "ok");

    // Verify Overview /status expiryRadar summary counts
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/status",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let radar = parse_json(&body)["expiryRadar"].clone();
    assert_eq!(radar["devices"]["expired"], 1);
    assert_eq!(radar["devices"]["within24h"], 1);
    assert_eq!(radar["devices"]["within7d"], 1);
    assert_eq!(radar["devices"]["ok"], 2); // admin + cert-ok
    assert_eq!(radar["devices"]["unknown"], 1); // legacy_id
    assert_eq!(radar["enrollments"]["expired"], 1);
    assert_eq!(radar["enrollments"]["within24h"], 1);
    assert_eq!(radar["enrollments"]["within7d"], 1);
    assert_eq!(radar["enrollments"]["ok"], 1);
}

#[test]
fn audit_export_jsonl_and_csv_filters_headers_and_ring_non_eviction() {
    let _audit_guard = AUDIT_RING_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let admin = fixture.identity("admin", true);
    let viewer = fixture.identity("viewer", true);
    fixture.store.set_admin(&admin.2, true).unwrap();

    let map_addr = fixture.start_map(Monitor::default(), SessionRegistry::default());
    let admin_cfg = fixture.client_config(Some(&admin));
    let viewer_cfg = fixture.client_config(Some(&viewer));
    let ok_headers = [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ];

    // Trigger a buffered mutation event so the ring buffer contains a known record
    assert_eq!(
        https_request(
            map_addr,
            admin_cfg.clone(),
            "POST",
            "/map/api/admin/channels",
            &ok_headers,
            br#"{"name":"audit-export-ch"}"#,
        )
        .0,
        201
    );

    let before = parse_json(
        &https_request(
            map_addr,
            admin_cfg.clone(),
            "GET",
            "/map/api/admin/audit?event=operator_channel_create&limit=1",
            &[],
            b"",
        )
        .2,
    );
    let seq_before = before["entries"][0]["seq"].as_u64().unwrap();
    let latest_before = parse_json(
        &https_request(
            map_addr,
            admin_cfg.clone(),
            "GET",
            "/map/api/admin/audit?limit=1",
            &[],
            b"",
        )
        .2,
    );
    let latest_seq_before = latest_before["entries"][0]["seq"].as_u64().unwrap();

    // Repeated read polls (sessions, templates, audit export) must NEVER append to or evict the ring buffer
    for _ in 0..10 {
        assert_eq!(
            https_request(
                map_addr,
                admin_cfg.clone(),
                "GET",
                "/map/api/admin/sessions",
                &[],
                b"",
            )
            .0,
            200
        );
        assert_eq!(
            https_request(
                map_addr,
                admin_cfg.clone(),
                "GET",
                "/map/api/admin/enrollment-templates",
                &[],
                b"",
            )
            .0,
            200
        );
    }

    // Export JSONL with event filter
    let (status, head, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/audit/export?format=jsonl&event=operator_channel_create",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(head.contains("Cache-Control: no-store"));
    assert!(head.contains("attachment; filename=\"rusty-tak-audit.jsonl\""));
    let text = String::from_utf8(body).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(!lines.is_empty());
    for line in &lines {
        let obj: Value = serde_json::from_str(line).unwrap();
        assert_eq!(obj["event"], "operator_channel_create");
        assert!(obj["timestamp"].as_str().unwrap().ends_with('Z'));
    }

    // Export CSV with event filter
    let (status, head, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/audit/export?format=csv&event=operator_channel_create",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(head.contains("Cache-Control: no-store"));
    assert!(head.contains("attachment; filename=\"rusty-tak-audit.csv\""));
    let csv = String::from_utf8(body).unwrap();
    let mut csv_lines = csv.lines();
    assert_eq!(
        csv_lines.next().unwrap(),
        "seq,timestamp_ms,timestamp,event,outcome,actor,identity,session"
    );
    let first_data = csv_lines.next().unwrap();
    assert!(first_data.contains("operator_channel_create"));
    assert!(!csv.contains("BEGIN CERTIFICATE"));

    // Confirm allowed read polls and exports did not advance the ring buffer
    let latest_after_reads = parse_json(
        &https_request(
            map_addr,
            admin_cfg.clone(),
            "GET",
            "/map/api/admin/audit?limit=1",
            &[],
            b"",
        )
        .2,
    );
    assert_eq!(
        latest_after_reads["entries"][0]["seq"].as_u64(),
        Some(latest_seq_before),
        "allowed read polls and audit exports must not append to the ring buffer"
    );

    // Invalid format -> 400; non-admin -> 403
    assert_eq!(
        https_request(
            map_addr,
            admin_cfg.clone(),
            "GET",
            "/map/api/admin/audit/export?format=xml",
            &[],
            b"",
        )
        .0,
        400
    );
    assert_eq!(
        https_request(
            map_addr,
            viewer_cfg,
            "GET",
            "/map/api/admin/audit/export?format=jsonl",
            &[],
            b"",
        )
        .0,
        403
    );

    // Confirm seq_before is still present and polls did not advance the ring buffer
    let after = parse_json(
        &https_request(
            map_addr,
            admin_cfg,
            "GET",
            "/map/api/admin/audit?event=operator_channel_create&limit=10",
            &[],
            b"",
        )
        .2,
    );
    assert!(
        after["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["seq"].as_u64() == Some(seq_before)),
        "read polls and exports must not evict buffered audit records"
    );
}
