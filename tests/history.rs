//! Integration tests for RT-33 persisted CoT track history with retention and KML/GeoJSON export.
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
    device,
    history::{self, Store as HistoryStore},
    https,
    monitor::Monitor,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream, UdpSocket},
    process::{Child, Command, Output, Stdio},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn ca() -> (Certificate, Issuer<'static, KeyPair>) {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let key = KeyPair::generate().unwrap();
    (params.self_signed(&key).unwrap(), Issuer::new(params, key))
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

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn zulu(offset_secs: i64) -> String {
    let dt = OffsetDateTime::now_utc() + time::Duration::seconds(offset_secs);
    dt.format(&Rfc3339).unwrap()
}

fn cot_event(uid: &str, callsign: &str, cot_type: &str, lat: f64, lon: f64, hae: &str) -> String {
    let now = zulu(0);
    let stale = zulu(300);
    format!(
        r#"<event version="2.0" uid="{uid}" type="{cot_type}" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="{lat:.6}" lon="{lon:.6}" hae="{hae}" ce="10" le="10"/><detail><contact callsign="{callsign}"/></detail></event>"#
    )
}

struct Fixture {
    dir: tempfile::TempDir,
    root: Certificate,
    issuer: Issuer<'static, KeyPair>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("rt-33-history-")
            .tempdir()
            .unwrap();
        let (root, issuer) = ca();
        let (cert, key) = leaf(&issuer, true);
        fs::write(dir.path().join("server.pem"), cert.pem()).unwrap();
        fs::write(dir.path().join("key.pem"), key.serialize_pem()).unwrap();
        fs::write(dir.path().join("ca.pem"), root.pem()).unwrap();

        let assets = dir.path().join("assets");
        fs::create_dir_all(assets.join("assets")).unwrap();
        fs::write(
            assets.join("index.html"),
            "<!doctype html><title>map</title>",
        )
        .unwrap();
        fs::write(assets.join("assets/app.js"), "console.log('ok')").unwrap();
        fs::write(assets.join("assets/app.css"), "body{}").unwrap();

        let fixture = Self { dir, root, issuer };
        fixture.cli(&["device", "init", "--store", "devices.sqlite"]);
        fixture.cli(&[
            "channel",
            "create",
            "--store",
            "devices.sqlite",
            "--name",
            "ops",
        ]);
        fixture.cli(&[
            "channel",
            "create",
            "--store",
            "devices.sqlite",
            "--name",
            "recon",
        ]);
        fixture
    }

    fn run_bin(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args(args)
            .current_dir(self.dir.path())
            .output()
            .unwrap()
    }

    fn cli(&self, args: &[&str]) -> String {
        let output = self.run_bin(args);
        assert!(
            output.status.success(),
            "command {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn device(&self, name: &str, register: bool) -> (Certificate, KeyPair, String) {
        let (cert, key) = leaf(&self.issuer, false);
        let cert_name = format!("{name}.pem");
        fs::write(self.dir.path().join(&cert_name), cert.pem()).unwrap();
        let id = if register {
            self.cli(&[
                "device",
                "create",
                "--store",
                "devices.sqlite",
                "--cert",
                &cert_name,
            ])
        } else {
            device::identity(cert.der())
        };
        (cert, key, id)
    }

    fn grant(&self, id: &str, channel: &str, mode: &str) {
        self.cli(&[
            "channel",
            "set",
            "--store",
            "devices.sqlite",
            "--name",
            channel,
            "--id",
            id,
            "--mode",
            mode,
        ]);
    }

    fn set_admin(&self, id: &str, enabled: bool) {
        self.cli(&[
            "device",
            "set-admin",
            "--store",
            "devices.sqlite",
            "--id",
            id,
            "--enabled",
            if enabled { "true" } else { "false" },
        ]);
    }

    fn disable(&self, id: &str) {
        self.cli(&["device", "disable", "--store", "devices.sqlite", "--id", id]);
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

    fn audit_log(&self) -> String {
        fs::read_to_string(self.dir.path().join("audit.log")).unwrap_or_default()
    }
}

struct RunningServer {
    child: Child,
    cot_addr: SocketAddr,
    map_addr: SocketAddr,
    udp_addr: Option<SocketAddr>,
}

impl RunningServer {
    fn start(fixture: &Fixture, extra_args: &[&str], expect_udp: bool) -> Self {
        let mut args = vec![
            "--bind",
            "127.0.0.1:0",
            "--cert",
            "server.pem",
            "--key",
            "key.pem",
            "--client-ca",
            "ca.pem",
            "--device-store",
            "devices.sqlite",
            "--map-bind",
            "127.0.0.1:0",
            "--map-assets",
            "assets",
        ];
        args.extend_from_slice(extra_args);
        let mut child = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args(&args)
            .current_dir(fixture.dir.path())
            .stdout(Stdio::piped())
            .stderr(fs::File::create(fixture.dir.path().join("audit.log")).unwrap())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });

        let mut cot_addr = None;
        let mut map_addr = None;
        let mut udp_addr = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while cot_addr.is_none() || map_addr.is_none() || (expect_udp && udp_addr.is_none()) {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for server startup");
            let line = rx.recv_timeout(remaining).unwrap();
            if let Some(rest) = line.strip_prefix("Listening on ") {
                cot_addr = Some(rest.parse().unwrap());
            } else if let Some(rest) = line.strip_prefix("Browser map listening on ") {
                map_addr = Some(rest.parse().unwrap());
            } else if let Some(rest) = line.strip_prefix("UDP CoT ingest listening on ") {
                udp_addr = Some(rest.parse().unwrap());
            }
        }
        Self {
            child,
            cot_addr: cot_addr.unwrap(),
            map_addr: map_addr.unwrap(),
            udp_addr,
        }
    }

    fn stop(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn send_cot_with_barrier(addr: SocketAddr, config: Arc<ClientConfig>, events: &[String]) {
    let socket = TcpStream::connect(addr).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let conn = ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap();
    let mut stream = StreamOwned::new(conn, socket);
    let ping = cot_event("barrier-hb", "PING", "t-x-c-t", 0.0, 0.0, "0");
    for event in events {
        stream.write_all(event.as_bytes()).unwrap();
    }
    stream.write_all(ping.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut echo = vec![0u8; ping.len()];
    stream.read_exact(&mut echo).unwrap();
    assert_eq!(echo, ping.as_bytes());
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
        .expect("HTTP header terminator");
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
fn channel_isolation_udp_ingest_revocation_and_kml_geojson_exports() {
    let fixture = Fixture::new();
    let ops_sender = fixture.device("ops-sender", true);
    let recon_sender = fixture.device("recon-sender", true);
    let udp_sensor = fixture.device("udp-sensor", true);
    let ops_viewer = fixture.device("ops-viewer", true);
    let recon_viewer = fixture.device("recon-viewer", true);
    let no_access = fixture.device("no-access", true);
    let unregistered = fixture.device("unregistered", false);

    fixture.grant(&ops_sender.2, "ops", "send");
    fixture.grant(&recon_sender.2, "recon", "send");
    fixture.grant(&udp_sensor.2, "ops", "send");
    fixture.grant(&ops_viewer.2, "ops", "receive");
    fixture.grant(&recon_viewer.2, "recon", "receive");

    let server = RunningServer::start(
        &fixture,
        &[
            "--history-store",
            "history.sqlite",
            "--history-retention-hours",
            "48",
            "--udp-ingest",
            "127.0.0.1:0",
            "--udp-ingest-identity",
            &udp_sensor.2,
        ],
        true,
    );

    // Send 2 positions + a chat (non-positional) + heartbeat from ops_sender with XML-sensitive callsign
    let ops_ev1 = cot_event(
        "shared-uid-01",
        "ALPHA &lt;1&gt; &amp; &quot;HQ&quot;",
        "a-f-G-U-C",
        35.001,
        -109.991,
        "1250.5",
    );
    let ops_ev2 = cot_event(
        "shared-uid-01",
        "ALPHA &lt;1&gt; &amp; &quot;HQ&quot;",
        "a-f-G-U-C",
        35.005,
        -109.985,
        "1260.0",
    );
    let chat_ev = cot_event("chat-1", "CHAT", "b-t-f", 0.0, 0.0, "9999999.0");
    send_cot_with_barrier(
        server.cot_addr,
        fixture.client_config(Some(&ops_sender)),
        &[ops_ev1, ops_ev2, chat_ev],
    );

    // Send 1 position on recon reusing the exact same UID ("shared-uid-01")
    let recon_ev = cot_event(
        "shared-uid-01",
        "RECON-SECRET",
        "a-f-G-U-C",
        36.123,
        -111.456,
        "9999999.0",
    );
    send_cot_with_barrier(
        server.cot_addr,
        fixture.client_config(Some(&recon_sender)),
        &[recon_ev],
    );

    // Send 1 positional event via loopback UDP ingest on ops
    let udp_ev = cot_event("udp-adsb-1", "AIR-77", "a-n-A", 35.2, -109.7, "3500.0");
    let udp_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    udp_sock
        .send_to(udp_ev.as_bytes(), server.udp_addr.unwrap())
        .unwrap();

    // Poll until UDP event is persisted in history
    let ops_cfg = fixture.client_config(Some(&ops_viewer));
    let recon_cfg = fixture.client_config(Some(&recon_viewer));
    let no_access_cfg = fixture.client_config(Some(&no_access));
    let sender_cfg = fixture.client_config(Some(&ops_sender));
    let anon_cfg = fixture.client_config(None);
    let unreg_cfg = fixture.client_config(Some(&unregistered));

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut ops_json = Value::Null;
    while Instant::now() < deadline {
        let (status, _, body) = https_request(
            server.map_addr,
            ops_cfg.clone(),
            "GET",
            "/map/api/history",
            &[],
            b"",
        );
        assert_eq!(status, 200);
        let parsed = parse_json(&body);
        if parsed["count"].as_u64() == Some(3) {
            ops_json = parsed;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(ops_json["configured"], true);
    assert_eq!(ops_json["retentionHours"], 48);
    assert_eq!(
        ops_json["count"], 3,
        "expected 2 mTLS + 1 UDP ops points: {ops_json}"
    );
    let ops_records = ops_json["records"].as_array().unwrap();
    assert!(ops_records.iter().all(|r| r["channel"] == "ops"));
    assert!(
        !ops_json.to_string().contains("RECON-SECRET"),
        "ops viewer leaked recon record"
    );
    assert!(
        !ops_json.to_string().contains("barrier-hb") && !ops_json.to_string().contains("chat-1"),
        "heartbeats or chat leaked into history"
    );

    // /map/api/tracks advertises historyConfigured: true
    let (status, _, body) = https_request(
        server.map_addr,
        ops_cfg.clone(),
        "GET",
        "/map/api/tracks",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body)["historyConfigured"], true);

    // Auth boundaries
    let (status, _, _) = https_request(
        server.map_addr,
        anon_cfg,
        "GET",
        "/map/api/history",
        &[],
        b"",
    );
    assert_eq!(status, 401);
    let (status, _, _) = https_request(
        server.map_addr,
        unreg_cfg,
        "GET",
        "/map/api/history",
        &[],
        b"",
    );
    assert_eq!(status, 403);

    // Explicit unauthorized channel parameter -> 403
    let (status, _, _) = https_request(
        server.map_addr,
        ops_cfg.clone(),
        "GET",
        "/map/api/history?channel=recon",
        &[],
        b"",
    );
    assert_eq!(status, 403);

    // Send-only and no-access viewers receive zero records and 403 on explicit channel
    for cfg in [sender_cfg, no_access_cfg] {
        let (status, _, body) = https_request(
            server.map_addr,
            cfg.clone(),
            "GET",
            "/map/api/history",
            &[],
            b"",
        );
        assert_eq!(status, 200);
        assert_eq!(parse_json(&body)["count"], 0);
        let (status, _, _) = https_request(
            server.map_addr,
            cfg,
            "GET",
            "/map/api/history?channel=ops",
            &[],
            b"",
        );
        assert_eq!(status, 403);
    }

    // Invalid query parameters -> 400
    for bad in [
        "/map/api/history?format=csv",
        "/map/api/history?limit=0",
        "/map/api/history?limit=5001",
        "/map/api/history?since=not-a-date",
        "/map/api/history?since=2026-12-20T00:00:00Z&until=2026-12-19T00:00:00Z",
        "/map/api/history?unknown=1",
    ] {
        let (status, _, _) = https_request(server.map_addr, ops_cfg.clone(), "GET", bad, &[], b"");
        assert_eq!(status, 400, "expected 400 for {bad}");
    }

    // GeoJSON export: RFC 7946 FeatureCollection, Content-Type, Content-Disposition, Cache-Control
    let (status, head, body) = https_request(
        server.map_addr,
        ops_cfg.clone(),
        "GET",
        "/map/api/history?format=geojson&channel=ops",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(
        head.contains("Content-Type: application/geo+json"),
        "{head}"
    );
    assert!(head.contains("Cache-Control: no-store"), "{head}");
    assert!(
        head.contains("Content-Disposition: attachment; filename=\"rusty-tak-history.geojson\""),
        "{head}"
    );
    let geojson = parse_json(&body);
    assert_eq!(geojson["type"], "FeatureCollection");
    let features = geojson["features"].as_array().unwrap();
    // shared-uid-01 (2 pts => LineString + Point) + udp-adsb-1 (1 pt => Point) = 3 features
    assert_eq!(features.len(), 3, "{geojson}");
    assert!(features.iter().any(|f| {
        f["geometry"]["type"] == "LineString"
            && f["properties"]["uid"] == "shared-uid-01"
            && f["geometry"]["coordinates"][0] == json!([-109.991, 35.001, 1250.5])
    }));
    assert!(!geojson.to_string().contains("RECON-SECRET"));

    // KML export: valid KML 2.2 XML with strict escaping
    let (status, head, body) = https_request(
        server.map_addr,
        ops_cfg.clone(),
        "GET",
        "/map/api/history?format=kml&uid=shared-uid-01",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(
        head.contains("Content-Type: application/vnd.google-earth.kml+xml"),
        "{head}"
    );
    assert!(head.contains("Cache-Control: no-store"), "{head}");
    assert!(
        head.contains("Content-Disposition: attachment; filename=\"rusty-tak-history.kml\""),
        "{head}"
    );
    let kml_text = std::str::from_utf8(&body).unwrap();
    let kml_doc = roxmltree::Document::parse(kml_text).expect("valid KML 2.2");
    assert_eq!(kml_doc.root_element().tag_name().name(), "kml");
    assert!(kml_doc.descendants().any(|n| n.has_tag_name("LineString")));
    assert!(kml_doc.descendants().any(|n| n.has_tag_name("Point")));
    assert!(!kml_text.contains("RECON-SECRET"));
    assert!(!kml_text.contains("AIR-77"));

    // Recon viewer sees only recon's record
    let (status, _, body) = https_request(
        server.map_addr,
        recon_cfg.clone(),
        "GET",
        "/map/api/history",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let recon_json = parse_json(&body);
    assert_eq!(recon_json["count"], 1);
    assert_eq!(recon_json["records"][0]["callsign"], "RECON-SECRET");
    assert_eq!(recon_json["records"][0]["hae"], Value::Null);

    // Live grant revocation: ops-viewer immediately gets 0 records and 403 on ?channel=ops
    fixture.grant(&ops_viewer.2, "ops", "none");
    let (status, _, body) = https_request(
        server.map_addr,
        ops_cfg.clone(),
        "GET",
        "/map/api/history",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body)["count"], 0);
    let (status, _, _) = https_request(
        server.map_addr,
        ops_cfg,
        "GET",
        "/map/api/history?channel=ops",
        &[],
        b"",
    );
    assert_eq!(status, 403);

    // Live device disablement: recon-viewer immediately gets 403
    fixture.disable(&recon_viewer.2);
    let (status, _, _) = https_request(
        server.map_addr,
        recon_cfg,
        "GET",
        "/map/api/history",
        &[],
        b"",
    );
    assert_eq!(status, 403);

    server.stop();

    // Verify sanitized audit_v1 records (no raw CoT XML or callsigns)
    let audit = fixture.audit_log();
    assert!(audit.contains("event=history_export outcome=allowed"));
    assert!(audit.contains("event=history_export outcome=forbidden"));
    assert!(!audit.contains("RECON-SECRET"));
    assert!(!audit.contains("AIR-77"));
    assert!(!audit.contains("<event"));
}

#[test]
fn retention_policy_persists_across_restarts_and_cli_export_prune_work() {
    let fixture = Fixture::new();
    let sender = fixture.device("sender", true);
    fixture.grant(&sender.2, "ops", "send");

    // 1. Startup flag validation
    let bad = fixture.run_bin(&[
        "--bind",
        "127.0.0.1:0",
        "--cert",
        "server.pem",
        "--key",
        "key.pem",
        "--client-ca",
        "ca.pem",
        "--history-store",
        "history.sqlite",
    ]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("--device-store"));

    let bad_ret = fixture.run_bin(&[
        "--bind",
        "127.0.0.1:0",
        "--cert",
        "server.pem",
        "--key",
        "key.pem",
        "--client-ca",
        "ca.pem",
        "--device-store",
        "devices.sqlite",
        "--history-store",
        "history.sqlite",
        "--history-retention-hours",
        "9000",
    ]);
    assert!(!bad_ret.status.success());

    // 2. Initialize store with 24h retention and seed 1 old (30h ago) + 1 fresh (10m ago) record
    let store_path = fixture.dir.path().join("history.sqlite");
    let devices = device::Store::open(&fixture.dir.path().join("devices.sqlite")).unwrap();
    let store = HistoryStore::open_or_init(&store_path, Some(24)).unwrap();
    let now = now_ms();
    let old_ev = cot_event("old-unit", "OLD-UNIT", "a-f-G", 34.9, -110.1, "100.0");
    let mid_ev = cot_event("mid-unit", "MID-UNIT", "a-f-G", 35.0, -110.0, "200.0");
    let fresh_ev = cot_event("fresh-unit", "FRESH-UNIT", "a-f-G", 35.1, -109.9, "300.0");
    store
        .observe_identity_at(&devices, &sender.2, old_ev.as_bytes(), now - 30 * 3_600_000)
        .unwrap();
    store
        .observe_identity_at(&devices, &sender.2, mid_ev.as_bytes(), now - 5 * 3_600_000)
        .unwrap();
    store
        .observe_identity_at(&devices, &sender.2, fresh_ev.as_bytes(), now - 600_000)
        .unwrap();

    // Query already hides the 30h-old expired record before prune runs
    let queried = store.query(&history::Query::default()).unwrap();
    assert_eq!(queried.retention_hours, 24);
    assert_eq!(queried.records.len(), 2);
    assert!(queried.records.iter().all(|r| r.uid != "old-unit"));
    drop(store);

    // 3. Restart server WITHOUT --history-retention-hours: preserves 24h policy & prunes 30h-old row on startup
    let server = RunningServer::start(&fixture, &["--history-store", "history.sqlite"], false);
    let viewer = fixture.device("viewer", true);
    fixture.grant(&viewer.2, "ops", "receive");
    fixture.set_admin(&viewer.2, true);
    let admin_cfg = fixture.client_config(Some(&viewer));

    let (status, _, body) = https_request(
        server.map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/history",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let hist = parse_json(&body);
    assert_eq!(hist["configured"], true);
    assert_eq!(hist["retentionHours"], 24);
    assert_eq!(hist["recordCount"], 2);
    assert_eq!(hist["trackCount"], 2);
    server.stop();

    // 4. CLI export (KML to file, GeoJSON to stdout)
    let kml_out = fixture.dir.path().join("export.kml");
    fixture.cli(&[
        "history",
        "export",
        "--store",
        "history.sqlite",
        "--format",
        "kml",
        "--channel",
        "ops",
        "--output",
        kml_out.to_str().unwrap(),
    ]);
    let kml_text = fs::read_to_string(&kml_out).unwrap();
    let doc = roxmltree::Document::parse(&kml_text).expect("CLI KML valid");
    assert_eq!(doc.root_element().tag_name().name(), "kml");
    assert!(kml_text.contains("FRESH-UNIT"));
    assert!(kml_text.contains("MID-UNIT"));
    assert!(!kml_text.contains("OLD-UNIT"));

    let geojson_stdout = fixture.cli(&[
        "history",
        "export",
        "--store",
        "history.sqlite",
        "--format",
        "geojson",
        "--uid",
        "fresh-unit",
    ]);
    let gj: Value = serde_json::from_str(&geojson_stdout).unwrap();
    assert_eq!(gj["type"], "FeatureCollection");
    assert_eq!(gj["features"].as_array().unwrap().len(), 1);
    assert_eq!(gj["features"][0]["properties"]["uid"], "fresh-unit");

    // 5. CLI prune tightening retention to 2 hours removes mid-unit (5h old) and persists 2h policy
    let prune_out = fixture.cli(&[
        "history",
        "prune",
        "--store",
        "history.sqlite",
        "--retention-hours",
        "2",
    ]);
    assert_eq!(prune_out, "pruned=1 remaining=1 retention_hours=2");

    // Restarting without --history-retention-hours preserves the 2h policy
    let reopened = HistoryStore::open_or_init(&store_path, None).unwrap();
    let status = reopened.status().unwrap();
    assert_eq!(status.retention_hours, 2);
    assert_eq!(status.record_count, 1);
}

#[test]
fn fail_closed_on_corrupted_store_at_startup_and_runtime_plus_admin_audit_ring() {
    let fixture = Fixture::new();
    let admin = fixture.device("admin", true);
    let viewer = fixture.device("viewer", true);
    fixture.set_admin(&admin.2, true);
    fixture.grant(&admin.2, "ops", "both");
    fixture.grant(&viewer.2, "ops", "receive");

    // 1. Corrupted file at startup fails closed
    let corrupt_path = fixture.dir.path().join("corrupt.sqlite");
    fs::write(&corrupt_path, b"not a valid sqlite database at all").unwrap();
    let bad_start = fixture.run_bin(&[
        "--bind",
        "127.0.0.1:0",
        "--cert",
        "server.pem",
        "--key",
        "key.pem",
        "--client-ca",
        "ca.pem",
        "--device-store",
        "devices.sqlite",
        "--history-store",
        "corrupt.sqlite",
    ]);
    assert!(
        !bad_start.status.success(),
        "server must fail closed on corrupt history store at startup"
    );
    let bad_cli = fixture.run_bin(&[
        "history",
        "export",
        "--store",
        "corrupt.sqlite",
        "--format",
        "geojson",
    ]);
    assert!(!bad_cli.status.success());

    // 2. Unconfigured BrowserMap cleanly returns 404 on /map/api/history, configured:false on admin, 409 on prune
    let devices = device::Store::open(&fixture.dir.path().join("devices.sqlite")).unwrap();
    let unconf_map = Arc::new(
        BrowserMap::open(
            rusty_tak::store_registry::StoreRegistry::from_devices(devices.clone()),
            &fixture.dir.path().join("assets"),
            None,
            None,
        )
        .unwrap()
        .with_monitor(Monitor::default()),
    );
    let (unconf_listener, unconf_tls) = https::bind(
        "127.0.0.1:0".parse().unwrap(),
        &fixture.dir.path().join("server.pem"),
        &fixture.dir.path().join("key.pem"),
        &fixture.dir.path().join("ca.pem"),
    )
    .unwrap();
    let unconf_addr = unconf_listener.local_addr().unwrap();
    thread::spawn(move || {
        let _ = https::serve_with_options(
            unconf_listener,
            unconf_tls,
            https::Options::browser_map(),
            move |r| unconf_map.handle(r),
        );
    });

    let admin_cfg = fixture.client_config(Some(&admin));
    let viewer_cfg = fixture.client_config(Some(&viewer));

    let (status, _, body) = https_request(
        unconf_addr,
        viewer_cfg.clone(),
        "GET",
        "/map/api/tracks",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body)["historyConfigured"], false);

    let (status, _, body) = https_request(
        unconf_addr,
        viewer_cfg.clone(),
        "GET",
        "/map/api/history",
        &[],
        b"",
    );
    assert_eq!(status, 404);
    assert_eq!(parse_json(&body)["configured"], false);

    let (status, _, body) = https_request(
        unconf_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/history",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert_eq!(parse_json(&body)["configured"], false);

    let (status, _, _) = https_request(
        unconf_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/history/prune",
        &[
            ("Origin", "https://localhost"),
            ("Content-Type", "application/json"),
        ],
        b"{}",
    );
    assert_eq!(status, 409);

    // 3. Configured BrowserMap: test Admin endpoints, CSRF, unknown JSON fields, audit ring non-eviction, and runtime corruption -> 503
    let hist_path = fixture.dir.path().join("live-history.sqlite");
    let hist_store = HistoryStore::open_or_init(&hist_path, Some(12)).unwrap();
    let ev = cot_event("u-live", "LIVE-TRACK", "a-f-G", 35.0, -110.0, "500.0");
    hist_store
        .observe_identity(&devices, &admin.2, ev.as_bytes())
        .unwrap();

    let conf_map = Arc::new(
        BrowserMap::open(
            rusty_tak::store_registry::StoreRegistry::from_devices(devices)
                .with_history(Some(hist_store)),
            &fixture.dir.path().join("assets"),
            None,
            None,
        )
        .unwrap()
        .with_monitor(Monitor::default()),
    );
    let (conf_listener, conf_tls) = https::bind(
        "127.0.0.1:0".parse().unwrap(),
        &fixture.dir.path().join("server.pem"),
        &fixture.dir.path().join("key.pem"),
        &fixture.dir.path().join("ca.pem"),
    )
    .unwrap();
    let conf_addr = conf_listener.local_addr().unwrap();
    thread::spawn(move || {
        let _ = https::serve_with_options(
            conf_listener,
            conf_tls,
            https::Options::browser_map(),
            move |r| conf_map.handle(r),
        );
    });

    // Non-admin denied on admin history endpoints
    let (status, _, _) = https_request(
        conf_addr,
        viewer_cfg.clone(),
        "GET",
        "/map/api/admin/history",
        &[],
        b"",
    );
    assert_eq!(status, 403);
    let (status, _, _) = https_request(
        conf_addr,
        viewer_cfg.clone(),
        "POST",
        "/map/api/admin/history/prune",
        &[
            ("Origin", "https://localhost"),
            ("Content-Type", "application/json"),
        ],
        b"{}",
    );
    assert_eq!(status, 403);

    // Admin CSRF check on POST /map/api/admin/history/prune
    let (status, _, _) = https_request(
        conf_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/history/prune",
        &[("Content-Type", "application/json")],
        b"{}",
    );
    assert_eq!(status, 403);

    // Strict unknown JSON field rejection -> 400
    let (status, _, _) = https_request(
        conf_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/history/prune",
        &[
            ("Origin", "https://localhost"),
            ("Content-Type", "application/json"),
        ],
        br#"{"unexpected":true}"#,
    );
    assert_eq!(status, 400);

    // Out-of-bounds retentionHours -> 400
    let (status, _, _) = https_request(
        conf_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/history/prune",
        &[
            ("Origin", "https://localhost"),
            ("Content-Type", "application/json"),
        ],
        br#"{"retentionHours":0}"#,
    );
    assert_eq!(status, 400);

    // Valid admin prune commits and writes a buffered audit event
    let (status, _, body) = https_request(
        conf_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/history/prune",
        &[
            ("Origin", "https://localhost"),
            ("Content-Type", "application/json"),
        ],
        br#"{"retentionHours":24}"#,
    );
    assert_eq!(status, 200);
    let pruned = parse_json(&body);
    assert_eq!(pruned["retentionHours"], 24);
    assert_eq!(pruned["remainingCount"], 1);

    // Poll GET /map/api/admin/history 520 times (> 500 ring capacity) and confirm
    // operator_history_prune was NOT evicted from the in-memory audit ring buffer!
    for _ in 0..520 {
        let (status, _, _) = https_request(
            conf_addr,
            admin_cfg.clone(),
            "GET",
            "/map/api/admin/history",
            &[],
            b"",
        );
        assert_eq!(status, 200);
    }
    let (status, _, body) = https_request(
        conf_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/audit?event=operator_history_prune&limit=10",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let audit_entries = parse_json(&body)["entries"].as_array().unwrap().clone();
    assert!(
        audit_entries
            .iter()
            .any(|e| e["event"] == "operator_history_prune" && e["outcome"] == "committed"),
        "GET /map/api/admin/history polls must not evict buffered audit entries: {audit_entries:?}"
    );

    // Runtime corruption: overwrite live-history.sqlite and remove WAL sidecars -> all endpoints fail closed with 503
    let _ = fs::remove_file(fixture.dir.path().join("live-history.sqlite-wal"));
    let _ = fs::remove_file(fixture.dir.path().join("live-history.sqlite-shm"));
    fs::write(&hist_path, b"corrupted runtime sqlite bytes").unwrap();

    for (method, path, headers, body) in [
        ("GET", "/map/api/history", &[][..], &b""[..]),
        ("GET", "/map/api/admin/history", &[][..], &b""[..]),
        ("GET", "/map/api/admin/status", &[][..], &b""[..]),
        (
            "POST",
            "/map/api/admin/history/prune",
            &[
                ("Origin", "https://localhost"),
                ("Content-Type", "application/json"),
            ][..],
            &b"{}"[..],
        ),
    ] {
        let (status, _, resp_body) =
            https_request(conf_addr, admin_cfg.clone(), method, path, headers, body);
        assert_eq!(
            status,
            503,
            "expected 503 fail-closed on corrupted store for {method} {path}, got {status}: {}",
            String::from_utf8_lossy(&resp_body)
        );
        assert!(
            !String::from_utf8_lossy(&resp_body).contains("LIVE-TRACK"),
            "corrupted store must not leak track data"
        );
    }
}
