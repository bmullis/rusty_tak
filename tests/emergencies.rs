//! Integration tests for RT-35 persistent active emergency alerts.
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, KeyUsagePurpose,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream, UdpSocket},
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use time::{OffsetDateTime, macros::format_description};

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

fn zulu_offset(delta_secs: i64) -> String {
    let ts = OffsetDateTime::now_utc() + time::Duration::seconds(delta_secs);
    ts.format(format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
    ))
    .unwrap()
}

fn emergency_activate_xml(
    uid: &str,
    callsign: &str,
    emergency_type: &str,
    stale_secs: i64,
    lat: f64,
    lon: f64,
) -> Vec<u8> {
    let now = zulu_offset(0);
    let stale = zulu_offset(stale_secs);
    format!(
        concat!(
            r#"<event version="2.0" uid="{uid}" type="b-a-o-tbl" how="m-g" "#,
            r#"time="{now}" start="{now}" stale="{stale}">"#,
            r#"<point lat="{lat:.6}" lon="{lon:.6}" hae="0" ce="10" le="10"/>"#,
            r#"<detail><contact callsign="{callsign}"/><emergency type="{emergency_type}">{callsign}</emergency></detail>"#,
            r#"</event>"#
        ),
        uid = uid,
        now = now,
        stale = stale,
        lat = lat,
        lon = lon,
        callsign = callsign,
        emergency_type = emergency_type,
    )
    .into_bytes()
}

fn emergency_cancel_xml(uid: &str, cancel_value: &str) -> Vec<u8> {
    let now = zulu_offset(0);
    let stale = zulu_offset(120);
    format!(
        concat!(
            r#"<event version="2.0" uid="{uid}" type="b-a-o-tbl" how="m-g" "#,
            r#"time="{now}" start="{now}" stale="{stale}">"#,
            r#"<point lat="0" lon="0" hae="0" ce="9999999" le="9999999"/>"#,
            r#"<detail><emergency cancel="{cancel_value}"/></detail>"#,
            r#"</event>"#
        ),
        uid = uid,
        now = now,
        stale = stale,
        cancel_value = cancel_value,
    )
    .into_bytes()
}

fn heartbeat_xml(uid: &str) -> Vec<u8> {
    let now = zulu_offset(0);
    let stale = zulu_offset(60);
    format!(
        concat!(
            r#"<event version="2.0" uid="{uid}" type="t-x-c-t" how="m-g" "#,
            r#"time="{now}" start="{now}" stale="{stale}">"#,
            r#"<point lat="0" lon="0" hae="0" ce="0" le="0"/><detail/></event>"#
        ),
        uid = uid,
        now = now,
        stale = stale,
    )
    .into_bytes()
}

struct Fixture {
    dir: tempfile::TempDir,
    root: Certificate,
    issuer: Issuer<'static, KeyPair>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("rt-35-emergencies-")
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
            "other",
        ]);
        fixture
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

    fn run_bin(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args(args)
            .current_dir(self.dir.path())
            .output()
            .unwrap()
    }

    fn register_device(&self, name: &str) -> (Certificate, KeyPair, String) {
        let (cert, key) = leaf(&self.issuer, false);
        let cert_name = format!("{name}.pem");
        fs::write(self.dir.path().join(&cert_name), cert.pem()).unwrap();
        let id = self.cli(&[
            "device",
            "create",
            "--store",
            "devices.sqlite",
            "--cert",
            &cert_name,
        ]);
        (cert, key, id)
    }

    fn unregistered_device(&self) -> (Certificate, KeyPair) {
        leaf(&self.issuer, false)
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

    fn tls_config(&self, client: Option<(&Certificate, &KeyPair)>) -> Arc<ClientConfig> {
        let mut roots = RootCertStore::empty();
        roots.add(self.root.der().clone()).unwrap();
        let builder = ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots);
        let config = match client {
            Some((cert, key)) => builder
                .with_client_auth_cert(
                    vec![cert.der().clone()],
                    PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
                )
                .unwrap(),
            None => builder.with_no_client_auth(),
        };
        Arc::new(config)
    }

    fn connect_cot(
        &self,
        addr: SocketAddr,
        cert: &Certificate,
        key: &KeyPair,
    ) -> StreamOwned<ClientConnection, TcpStream> {
        let socket = TcpStream::connect(addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let conn = ClientConnection::new(
            self.tls_config(Some((cert, key))),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap();
        let mut tls = StreamOwned::new(conn, socket);
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock).unwrap();
        }
        tls
    }

    fn https_get(
        &self,
        addr: SocketAddr,
        client: Option<(&Certificate, &KeyPair)>,
        target: &str,
    ) -> (u16, String, Vec<u8>) {
        let socket = TcpStream::connect(addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let conn = ClientConnection::new(
            self.tls_config(client),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap();
        let mut tls = StreamOwned::new(conn, socket);
        write!(
            tls,
            "GET {target} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        tls.flush().unwrap();
        let mut raw = Vec::new();
        let _ = tls.read_to_end(&mut raw);
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP response header terminator");
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status: u16 = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (status, head, raw[split + 4..].to_vec())
    }
}

struct RunningServer {
    child: Child,
    cot_addr: SocketAddr,
    map_addr: SocketAddr,
    udp_addr: Option<SocketAddr>,
    stderr_path: std::path::PathBuf,
}

impl RunningServer {
    fn start(fixture: &Fixture, extra_args: &[&str]) -> Self {
        let stderr_path = fixture.dir.path().join(format!(
            "stderr-{}.log",
            rusty_tak::device::identity(
                format!(
                    "{:?}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                )
                .as_bytes()
            )
        ));
        let stderr_file = fs::File::create(&stderr_path).unwrap();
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
            .stderr(Stdio::from(stderr_file))
            .spawn()
            .unwrap();

        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut cot_addr = None;
        let mut map_addr = None;
        let mut udp_addr = None;
        let expect_udp = extra_args.contains(&"--udp-ingest");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap();
            if n == 0 {
                break;
            }
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Listening on ") {
                cot_addr = Some(rest.parse().unwrap());
            } else if let Some(rest) = trimmed.strip_prefix("UDP CoT ingest listening on ") {
                udp_addr = Some(rest.parse().unwrap());
            } else if let Some(rest) = trimmed.strip_prefix("Browser map listening on ") {
                map_addr = Some(rest.parse().unwrap());
            }
            if cot_addr.is_some() && map_addr.is_some() && (!expect_udp || udp_addr.is_some()) {
                break;
            }
        }
        assert!(
            cot_addr.is_some() && map_addr.is_some(),
            "server did not start; stderr:\n{}",
            fs::read_to_string(&stderr_path).unwrap_or_default()
        );
        thread::spawn(move || {
            let mut sink = String::new();
            while reader.read_line(&mut sink).unwrap_or(0) > 0 {
                sink.clear();
            }
        });
        Self {
            child,
            cot_addr: cot_addr.unwrap(),
            map_addr: map_addr.unwrap(),
            udp_addr,
            stderr_path,
        }
    }

    fn stderr(&self) -> String {
        fs::read_to_string(&self.stderr_path).unwrap_or_default()
    }

    fn stop(mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stderr()
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn send_with_barrier(stream: &mut StreamOwned<ClientConnection, TcpStream>, frame: &[u8]) {
    let ping = heartbeat_xml("barrier-ping");
    stream.write_all(frame).unwrap();
    stream.write_all(&ping).unwrap();
    stream.flush().unwrap();
    let mut reader = rusty_tak::CotReader::new(stream);
    let echo = reader.next().unwrap().unwrap();
    assert_eq!(echo, ping);
}

fn read_replayed_frames(
    stream: &mut StreamOwned<ClientConnection, TcpStream>,
    wait: Duration,
) -> Vec<Vec<u8>> {
    let orig = stream.sock.read_timeout().unwrap();
    stream
        .sock
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let deadline = Instant::now() + wait;
    let mut bytes = Vec::new();
    let mut buf = [0u8; 8192];
    while Instant::now() < deadline {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => bytes.extend_from_slice(&buf[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break,
        }
    }
    stream.sock.set_read_timeout(orig).unwrap();
    rusty_tak::CotReader::new(std::io::Cursor::new(bytes))
        .map(Result::unwrap)
        .collect()
}

fn read_next_frame(stream: &mut StreamOwned<ClientConnection, TcpStream>) -> Vec<u8> {
    let mut reader = rusty_tak::CotReader::new(stream);
    reader.next().unwrap().unwrap()
}

#[test]
fn cli_validation_and_corrupt_store_fail_closed_at_startup() {
    let fixture = Fixture::new();

    // --emergency-store requires --device-store
    let out = fixture.run_bin(&[
        "--bind",
        "127.0.0.1:0",
        "--cert",
        "server.pem",
        "--key",
        "key.pem",
        "--client-ca",
        "ca.pem",
        "--emergency-store",
        "emergencies.sqlite",
    ]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("--emergency-store requires --device-store")
    );

    // --emergency-max-age-secs requires --emergency-store
    let out = fixture.run_bin(&[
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
        "--emergency-max-age-secs",
        "120",
    ]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("--emergency-max-age-secs requires --emergency-store")
    );

    // Out-of-range --emergency-max-age-secs rejected
    for bad in ["0", "59", "604801", "notanumber"] {
        let out = fixture.run_bin(&[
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
            "--emergency-store",
            "emergencies.sqlite",
            "--emergency-max-age-secs",
            bad,
        ]);
        assert!(!out.status.success(), "expected failure for {bad}");
    }

    // Corrupt emergency store fails closed at startup
    fs::write(fixture.dir.path().join("corrupt.sqlite"), b"garbage-bytes").unwrap();
    let out = fixture.run_bin(&[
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
        "--emergency-store",
        "corrupt.sqlite",
    ]);
    assert!(!out.status.success());
}

#[test]
fn live_relay_late_joiner_replay_restart_persistence_isolation_and_cancellation() {
    let fixture = Fixture::new();
    let (ops_sender_c, ops_sender_k, ops_sender_id) = fixture.register_device("ops-sender");
    let (ops_live_c, ops_live_k, ops_live_id) = fixture.register_device("ops-live");
    let (ops_late_c, ops_late_k, ops_late_id) = fixture.register_device("ops-late");
    let (other_sender_c, other_sender_k, other_sender_id) = fixture.register_device("other-sender");
    let (other_viewer_c, other_viewer_k, other_viewer_id) = fixture.register_device("other-viewer");
    let (outsider_c, outsider_k, _outsider_id) = fixture.register_device("outsider");
    let (unreg_c, unreg_k) = fixture.unregistered_device();

    fixture.grant(&ops_sender_id, "ops", "send");
    fixture.grant(&ops_live_id, "ops", "receive");
    fixture.grant(&ops_late_id, "ops", "receive");
    fixture.grant(&other_sender_id, "other", "send");
    fixture.grant(&other_viewer_id, "other", "receive");

    // 1. Verify unconfigured server returns 404 {configured: false, emergencies: []} on /map/api/emergencies
    let unconfigured = RunningServer::start(&fixture, &[]);
    let (status, head, body) = fixture.https_get(
        unconfigured.map_addr,
        Some((&ops_late_c, &ops_late_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 404);
    assert!(head.contains("Cache-Control: no-store"));
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(parsed["configured"], false);
    assert_eq!(parsed["emergencies"], serde_json::json!([]));
    let (status, _, body) = fixture.https_get(
        unconfigured.map_addr,
        Some((&ops_late_c, &ops_late_k)),
        "/map/api/tracks",
    );
    assert_eq!(status, 200);
    let tracks_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(tracks_json["emergencies"], serde_json::json!([]));
    unconfigured.stop();

    // 2. Start configured server with --emergency-store and --emergency-max-age-secs 3600
    let server = RunningServer::start(
        &fixture,
        &[
            "--emergency-store",
            "emergencies.sqlite",
            "--emergency-max-age-secs",
            "3600",
        ],
    );

    // Unauthenticated -> 401, unregistered -> 403
    let (status, _, _) = fixture.https_get(server.map_addr, None, "/map/api/emergencies");
    assert_eq!(status, 401);
    let (status, _, _) = fixture.https_get(
        server.map_addr,
        Some((&unreg_c, &unreg_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 403);

    // Connect live ops receiver and other-channel receiver BEFORE activation
    let mut ops_live = fixture.connect_cot(server.cot_addr, &ops_live_c, &ops_live_k);
    let mut other_live = fixture.connect_cot(server.cot_addr, &other_viewer_c, &other_viewer_k);
    // Heartbeat echo ensures both sessions are registered in members.peers
    let ready1 = heartbeat_xml("live-ready-1");
    ops_live.write_all(&ready1).unwrap();
    ops_live.flush().unwrap();
    assert_eq!(read_next_frame(&mut ops_live), ready1);
    let ready2 = heartbeat_xml("live-ready-2");
    other_live.write_all(&ready2).unwrap();
    other_live.flush().unwrap();
    assert_eq!(read_next_frame(&mut other_live), ready2);

    // Activate emergency on `ops`
    let alert_xml = emergency_activate_xml(
        "SOS-OPS-01",
        "ALPHA-ONE",
        "911 Alert",
        600,
        35.012345,
        -109.987654,
    );
    let mut ops_sender = fixture.connect_cot(server.cot_addr, &ops_sender_c, &ops_sender_k);
    send_with_barrier(&mut ops_sender, &alert_xml);

    // Live ops receiver got it immediately; other-channel receiver got nothing
    assert_eq!(read_next_frame(&mut ops_live), alert_xml);
    assert!(read_replayed_frames(&mut other_live, Duration::from_millis(250)).is_empty());

    // Late joiner on `ops` receives replayed emergency immediately upon connect
    let mut ops_late = fixture.connect_cot(server.cot_addr, &ops_late_c, &ops_late_k);
    assert_eq!(read_next_frame(&mut ops_late), alert_xml);
    drop(ops_late);

    // Outsider and other-channel viewer connecting late receive NO replay
    let mut outsider_conn = fixture.connect_cot(server.cot_addr, &outsider_c, &outsider_k);
    assert!(read_replayed_frames(&mut outsider_conn, Duration::from_millis(250)).is_empty());
    drop(outsider_conn);
    let mut other_late = fixture.connect_cot(server.cot_addr, &other_viewer_c, &other_viewer_k);
    assert!(read_replayed_frames(&mut other_late, Duration::from_millis(250)).is_empty());
    drop(other_late);

    // Browser map APIs enforce strict channel isolation
    let (status, head, body) = fixture.https_get(
        server.map_addr,
        Some((&ops_late_c, &ops_late_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 200);
    assert!(head.contains("Cache-Control: no-store"));
    let em_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(em_json["configured"], true);
    assert_eq!(em_json["maxAgeSecs"], 3600);
    assert_eq!(em_json["emergencies"].as_array().unwrap().len(), 1);
    assert_eq!(em_json["emergencies"][0]["uid"], "SOS-OPS-01");
    assert_eq!(em_json["emergencies"][0]["callsign"], "ALPHA-ONE");
    assert_eq!(em_json["emergencies"][0]["emergencyType"], "911 Alert");
    assert_eq!(em_json["emergencies"][0]["channel"], "ops");

    let (status, _, body) = fixture.https_get(
        server.map_addr,
        Some((&ops_late_c, &ops_late_k)),
        "/map/api/tracks",
    );
    assert_eq!(status, 200);
    let tracks_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(tracks_json["emergencies"].as_array().unwrap().len(), 1);
    assert_eq!(tracks_json["emergencies"][0]["uid"], "SOS-OPS-01");

    // Other-channel viewer and outsider see zero emergencies
    for (c, k) in [
        (&other_viewer_c, &other_viewer_k),
        (&outsider_c, &outsider_k),
    ] {
        let (status, _, body) =
            fixture.https_get(server.map_addr, Some((c, k)), "/map/api/emergencies");
        assert_eq!(status, 200);
        let j: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(j["emergencies"], serde_json::json!([]));
    }

    drop(ops_live);
    drop(other_live);
    drop(ops_sender);
    let stderr_first = server.stop();
    assert!(
        stderr_first.contains(&format!(
            "event=emergency outcome=activated actor=peer identity={ops_sender_id}"
        )),
        "missing activation audit in:\n{stderr_first}"
    );
    assert!(
        !stderr_first.contains("ALPHA-ONE") && !stderr_first.contains("SOS-OPS-01"),
        "raw CoT/callsign leaked into audit stderr:\n{stderr_first}"
    );

    // 3. Restart server WITHOUT --emergency-max-age-secs -> persisted maxAgeSecs=3600 & alert survive!
    let restarted = RunningServer::start(&fixture, &["--emergency-store", "emergencies.sqlite"]);
    let (status, _, body) = fixture.https_get(
        restarted.map_addr,
        Some((&ops_late_c, &ops_late_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 200);
    let em_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(em_json["maxAgeSecs"], 3600);
    assert_eq!(em_json["emergencies"].as_array().unwrap().len(), 1);

    let mut ops_after_restart = fixture.connect_cot(restarted.cot_addr, &ops_late_c, &ops_late_k);
    assert_eq!(read_next_frame(&mut ops_after_restart), alert_xml);
    drop(ops_after_restart);

    // 4. Unauthorized cross-channel cancellation MUST BE DENIED and leave `ops` alert intact!
    let mut other_sender =
        fixture.connect_cot(restarted.cot_addr, &other_sender_c, &other_sender_k);
    let spoof_cancel = emergency_cancel_xml("SOS-OPS-01", "true");
    send_with_barrier(&mut other_sender, &spoof_cancel);
    drop(other_sender);

    let (status, _, body) = fixture.https_get(
        restarted.map_addr,
        Some((&ops_late_c, &ops_late_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 200);
    let em_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        em_json["emergencies"].as_array().unwrap().len(),
        1,
        "unauthorized cross-channel cancel must not remove ops alert"
    );

    // 5. Authorized cancellation removes alert immediately and stops late-joiner replay
    let mut ops_sender2 = fixture.connect_cot(restarted.cot_addr, &ops_sender_c, &ops_sender_k);
    let valid_cancel = emergency_cancel_xml("SOS-OPS-01", "TRUE");
    send_with_barrier(&mut ops_sender2, &valid_cancel);
    drop(ops_sender2);

    let (status, _, body) = fixture.https_get(
        restarted.map_addr,
        Some((&ops_late_c, &ops_late_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 200);
    let em_json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(em_json["emergencies"], serde_json::json!([]));

    let mut ops_after_cancel = fixture.connect_cot(restarted.cot_addr, &ops_late_c, &ops_late_k);
    assert!(
        read_replayed_frames(&mut ops_after_cancel, Duration::from_millis(250)).is_empty(),
        "cancelled emergency must not replay"
    );
    drop(ops_after_cancel);

    let stderr_second = restarted.stop();
    assert!(
        stderr_second.contains(&format!(
            "event=emergency outcome=cancel_denied actor=peer identity={other_sender_id}"
        )),
        "missing cancel_denied audit:\n{stderr_second}"
    );
    assert!(
        stderr_second.contains(&format!(
            "event=emergency outcome=cancelled actor=peer identity={ops_sender_id}"
        )),
        "missing cancelled audit:\n{stderr_second}"
    );
    assert!(
        !stderr_second.contains("SOS-OPS-01") && !stderr_second.contains("ALPHA-ONE"),
        "raw CoT leaked into stderr:\n{stderr_second}"
    );
}

#[test]
fn expiry_and_channel_revocation_stop_replay_and_api_visibility() {
    let fixture = Fixture::new();
    let (sender_c, sender_k, sender_id) = fixture.register_device("sender");
    let (viewer_c, viewer_k, viewer_id) = fixture.register_device("viewer");
    fixture.grant(&sender_id, "ops", "send");
    fixture.grant(&viewer_id, "ops", "receive");

    let server = RunningServer::start(&fixture, &["--emergency-store", "emergencies.sqlite"]);

    // Short stale (2 seconds) expires cleanly
    let short_alert =
        emergency_activate_xml("SOS-EXPIRING", "BRAVO-1", "In Contact", 2, 35.1, -110.1);
    let mut sender = fixture.connect_cot(server.cot_addr, &sender_c, &sender_k);
    send_with_barrier(&mut sender, &short_alert);

    let (status, _, body) = fixture.https_get(
        server.map_addr,
        Some((&viewer_c, &viewer_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 200);
    let j: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(j["emergencies"].as_array().unwrap().len(), 1);

    thread::sleep(Duration::from_millis(2300));
    let (status, _, body) = fixture.https_get(
        server.map_addr,
        Some((&viewer_c, &viewer_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 200);
    let j: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(j["emergencies"], serde_json::json!([]));

    let mut viewer = fixture.connect_cot(server.cot_addr, &viewer_c, &viewer_k);
    assert!(
        read_replayed_frames(&mut viewer, Duration::from_millis(250)).is_empty(),
        "expired emergency must not replay"
    );
    drop(viewer);

    // Long alert + channel revocation stops visibility and replay immediately
    let long_alert = emergency_activate_xml(
        "SOS-REVOKE",
        "CHARLIE-1",
        "Ring The Bell",
        600,
        35.2,
        -110.2,
    );
    send_with_barrier(&mut sender, &long_alert);
    drop(sender);

    let (status, _, body) = fixture.https_get(
        server.map_addr,
        Some((&viewer_c, &viewer_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["emergencies"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Revoke viewer's receive grant on ops
    fixture.grant(&viewer_id, "ops", "none");

    let (status, _, body) = fixture.https_get(
        server.map_addr,
        Some((&viewer_c, &viewer_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["emergencies"],
        serde_json::json!([])
    );

    let mut revoked_viewer = fixture.connect_cot(server.cot_addr, &viewer_c, &viewer_k);
    assert!(
        read_replayed_frames(&mut revoked_viewer, Duration::from_millis(250)).is_empty(),
        "revoked viewer must not receive emergency replay"
    );
    drop(revoked_viewer);
    server.stop();
}

#[test]
fn udp_ingest_activation_and_cancellation_and_tak_v1_support() {
    let fixture = Fixture::new();
    let (_udp_c, _udp_k, udp_id) = fixture.register_device("udp-bridge");
    let (v1_sender_c, v1_sender_k, v1_sender_id) = fixture.register_device("v1-sender");
    let (ops_viewer_c, ops_viewer_k, ops_viewer_id) = fixture.register_device("ops-viewer");
    let (other_viewer_c, other_viewer_k, other_viewer_id) = fixture.register_device("other-viewer");

    fixture.grant(&udp_id, "ops", "send");
    fixture.grant(&v1_sender_id, "ops", "send");
    fixture.grant(&ops_viewer_id, "ops", "receive");
    fixture.grant(&other_viewer_id, "other", "receive");

    let server = RunningServer::start(
        &fixture,
        &[
            "--encoding",
            "tak-v1",
            "--udp-ingest",
            "127.0.0.1:0",
            "--udp-ingest-identity",
            &udp_id,
            "--emergency-store",
            "emergencies.sqlite",
        ],
    );
    let udp_target = server.udp_addr.expect("UDP ingest addr");
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();

    // 1. UDP ingest activation -> visible on API + replayed to late joiner
    let udp_alert =
        emergency_activate_xml("SOS-UDP-1", "GATEWAY-911", "911 Alert", 600, 35.3, -110.3);
    udp.send_to(&udp_alert, udp_target).unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (status, _, body) = fixture.https_get(
            server.map_addr,
            Some((&ops_viewer_c, &ops_viewer_k)),
            "/map/api/emergencies",
        );
        assert_eq!(status, 200);
        let j: Value = serde_json::from_slice(&body).unwrap();
        if j["emergencies"].as_array().unwrap().len() == 1 {
            assert_eq!(j["emergencies"][0]["uid"], "SOS-UDP-1");
            assert_eq!(j["emergencies"][0]["callsign"], "GATEWAY-911");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for UDP emergency"
        );
        thread::sleep(Duration::from_millis(25));
    }

    // Other-channel viewer cannot see UDP emergency
    let (status, _, body) = fixture.https_get(
        server.map_addr,
        Some((&other_viewer_c, &other_viewer_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["emergencies"],
        serde_json::json!([])
    );

    // Late joiner receives replayed UDP emergency (after server tak-v1 advertisement)
    let mut late = fixture.connect_cot(server.cot_addr, &ops_viewer_c, &ops_viewer_k);
    let frames = read_replayed_frames(&mut late, Duration::from_millis(500));
    assert!(
        frames
            .iter()
            .any(|f| String::from_utf8_lossy(f).contains("SOS-UDP-1")),
        "expected SOS-UDP-1 replay, got {frames:?}"
    );
    drop(late);

    // 2. UDP ingest cancellation (`cancel="1"`) removes alert
    let udp_cancel = emergency_cancel_xml("SOS-UDP-1", "1");
    udp.send_to(&udp_cancel, udp_target).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (status, _, body) = fixture.https_get(
            server.map_addr,
            Some((&ops_viewer_c, &ops_viewer_k)),
            "/map/api/emergencies",
        );
        assert_eq!(status, 200);
        let j: Value = serde_json::from_slice(&body).unwrap();
        if j["emergencies"].as_array().unwrap().is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for UDP cancel"
        );
        thread::sleep(Duration::from_millis(25));
    }

    // 3. TAK Protocol v1 protobuf activation -> persisted and visible on API
    let mut v1_sender = fixture.connect_cot(server.cot_addr, &v1_sender_c, &v1_sender_k);
    // Read server's TAK v1 offer (t-x-takp-v)
    let offer = {
        let mut reader = rusty_tak::CotReader::new(&mut v1_sender);
        reader.next().unwrap().unwrap()
    };
    assert!(String::from_utf8_lossy(&offer).contains("t-x-takp-v"));
    // Request TAK v1 upgrade
    let req = format!(
        concat!(
            r#"<event version="2.0" uid="tak-req-1" type="t-x-takp-q" how="m-g" "#,
            r#"time="{now}" start="{now}" stale="{stale}">"#,
            r#"<point lat="0" lon="0" hae="0" ce="0" le="0"/>"#,
            r#"<detail><TakControl><TakRequest version="1"/></TakControl></detail></event>"#
        ),
        now = zulu_offset(0),
        stale = zulu_offset(60),
    );
    v1_sender.write_all(req.as_bytes()).unwrap();
    v1_sender.flush().unwrap();
    let resp = {
        let mut reader = rusty_tak::CotReader::new(&mut v1_sender);
        reader.next().unwrap().unwrap()
    };
    assert!(String::from_utf8_lossy(&resp).contains("t-x-takp-r"));

    // Send emergency encoded as TAK Protocol v1 protobuf
    let v1_alert = emergency_activate_xml(
        "SOS-TAKV1-1",
        "PROTO-ALPHA",
        "Troops In Contact",
        600,
        35.4,
        -110.4,
    );
    let proto_frame =
        rusty_tak::encoding::to_protobuf(&v1_alert, rusty_tak::MAX_EVENT_BYTES).unwrap();
    let proto_ping =
        rusty_tak::encoding::to_protobuf(&heartbeat_xml("v1-ping"), rusty_tak::MAX_EVENT_BYTES)
            .unwrap();
    v1_sender.write_all(&proto_frame).unwrap();
    v1_sender.write_all(&proto_ping).unwrap();
    v1_sender.flush().unwrap();
    // Wait for protobuf heartbeat echo
    let mut v1_reader =
        rusty_tak::encoding::Reader::new(&mut v1_sender, rusty_tak::MAX_EVENT_BYTES);
    v1_reader.use_protobuf();
    let echo = v1_reader.next_event().unwrap().unwrap();
    assert!(String::from_utf8_lossy(&echo).contains("v1-ping"));
    drop(v1_sender);

    let (status, _, body) = fixture.https_get(
        server.map_addr,
        Some((&ops_viewer_c, &ops_viewer_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 200);
    let j: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(j["emergencies"].as_array().unwrap().len(), 1);
    assert_eq!(j["emergencies"][0]["uid"], "SOS-TAKV1-1");
    assert_eq!(j["emergencies"][0]["callsign"], "PROTO-ALPHA");
    assert_eq!(j["emergencies"][0]["emergencyType"], "Troops In Contact");

    let stderr = server.stop();
    assert!(
        stderr.contains(&format!(
            "event=emergency outcome=activated actor=peer identity={udp_id} session=none"
        )),
        "expected UDP emergency activation with actor=peer:\n{stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "event=emergency outcome=cancelled actor=peer identity={udp_id} session=none"
        )),
        "expected UDP emergency cancellation with actor=peer:\n{stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "event=emergency outcome=activated actor=peer identity={v1_sender_id}"
        )),
        "expected TAK v1 emergency activation with actor=peer:\n{stderr}"
    );
    assert!(
        !stderr.contains("GATEWAY-911") && !stderr.contains("PROTO-ALPHA"),
        "callsign leaked into audit log:\n{stderr}"
    );
}

#[test]
fn runtime_store_corruption_fails_closed_with_503_and_bounded_capacity() {
    let fixture = Fixture::new();
    let (viewer_c, viewer_k, viewer_id) = fixture.register_device("viewer");
    fixture.grant(&viewer_id, "ops", "receive");

    let server = RunningServer::start(&fixture, &["--emergency-store", "emergencies.sqlite"]);

    // Healthy store returns 200
    let (status, _, _) = fixture.https_get(
        server.map_addr,
        Some((&viewer_c, &viewer_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 200);

    // Corrupt SQLite file at runtime
    let db_path = fixture.dir.path().join("emergencies.sqlite");
    let _ = fs::remove_file(fixture.dir.path().join("emergencies.sqlite-wal"));
    let _ = fs::remove_file(fixture.dir.path().join("emergencies.sqlite-shm"));
    fs::write(&db_path, b"corrupted-runtime-sqlite-file").unwrap();

    // Both /map/api/emergencies and /map/api/tracks fail closed with 503
    let (status, _, _) = fixture.https_get(
        server.map_addr,
        Some((&viewer_c, &viewer_k)),
        "/map/api/emergencies",
    );
    assert_eq!(status, 503);
    let (status, _, _) = fixture.https_get(
        server.map_addr,
        Some((&viewer_c, &viewer_k)),
        "/map/api/tracks",
    );
    assert_eq!(status, 503);

    let stderr = server.stop();
    assert!(
        stderr.contains("event=emergency_store outcome=unavailable actor=server"),
        "expected unavailable audit:\n{stderr}"
    );

    // Verify bounded active row cap (in-process store test)
    let dir = tempfile::tempdir().unwrap();
    let dev_path = dir.path().join("devices.sqlite");
    let em_path = dir.path().join("bounded.sqlite");
    let devices = rusty_tak::device::Store::init(&dev_path).unwrap();
    let (_, issuer) = ca();
    let (cert, _) = leaf(&issuer, false);
    let cert_path = dir.path().join("c.pem");
    fs::write(&cert_path, cert.pem()).unwrap();
    let sender_id = devices.create(&cert_path).unwrap();
    rusty_tak::channel::command(&[
        "create".into(),
        "--store".into(),
        dev_path.to_str().unwrap().into(),
        "--name".into(),
        "ops".into(),
    ])
    .unwrap();
    rusty_tak::channel::command(&[
        "set".into(),
        "--store".into(),
        dev_path.to_str().unwrap().into(),
        "--name".into(),
        "ops".into(),
        "--id".into(),
        sender_id.clone(),
        "--mode".into(),
        "send".into(),
    ])
    .unwrap();

    let store = rusty_tak::emergency::Store::open_or_init(Path::new(&em_path), Some(300))
        .unwrap()
        .with_max_active(2)
        .unwrap();
    let e1 = emergency_activate_xml("CAP-1", "C1", "911 Alert", 300, 35.0, -110.0);
    let e2 = emergency_activate_xml("CAP-2", "C2", "911 Alert", 300, 35.1, -110.1);
    let e3 = emergency_activate_xml("CAP-3", "C3", "911 Alert", 300, 35.2, -110.2);

    assert_eq!(
        store
            .observe_identity(&devices, &sender_id, None, &e1, None)
            .unwrap(),
        rusty_tak::emergency::ObserveOutcome::Activated(1)
    );
    assert_eq!(
        store
            .observe_identity(&devices, &sender_id, None, &e2, None)
            .unwrap(),
        rusty_tak::emergency::ObserveOutcome::Activated(1)
    );
    // Updating existing (CAP-1, ops) at capacity still succeeds
    assert_eq!(
        store
            .observe_identity(&devices, &sender_id, None, &e1, None)
            .unwrap(),
        rusty_tak::emergency::ObserveOutcome::Activated(1)
    );
    // Inserting a 3rd distinct emergency hits capacity cap
    assert_eq!(
        store
            .observe_identity(&devices, &sender_id, None, &e3, None)
            .unwrap(),
        rusty_tak::emergency::ObserveOutcome::CapacityExceeded
    );
    let (_, active) = store.list_active_for_channels(&["ops".into()]).unwrap();
    assert_eq!(active.len(), 2);

    // Partial multi-channel capacity hit: channel 1 succeeds and channel 2 exceeds cap -> emits both activated and capacity_exceeded
    rusty_tak::channel::command(&[
        "create".into(),
        "--store".into(),
        dev_path.to_str().unwrap().into(),
        "--name".into(),
        "bravo".into(),
    ])
    .unwrap();
    rusty_tak::channel::command(&[
        "set".into(),
        "--store".into(),
        dev_path.to_str().unwrap().into(),
        "--name".into(),
        "bravo".into(),
        "--id".into(),
        sender_id.clone(),
        "--mode".into(),
        "send".into(),
    ])
    .unwrap();
    let multi_path = dir.path().join("bounded-multi.sqlite");
    let multi_store = rusty_tak::emergency::Store::open_or_init(Path::new(&multi_path), Some(300))
        .unwrap()
        .with_max_active(3)
        .unwrap();
    assert_eq!(
        multi_store
            .observe_identity(&devices, &sender_id, None, &e1, None)
            .unwrap(),
        rusty_tak::emergency::ObserveOutcome::Activated(2)
    );
    let before = rusty_tak::audit::recent(rusty_tak::audit::Filter {
        event: Some("emergency"),
        outcome: Some("capacity_exceeded"),
        actor: Some("peer"),
        limit: 50,
    })
    .entries
    .first()
    .map(|e| e.seq)
    .unwrap_or(0);
    // Only 1 slot left out of 3, so e2 stores on 1 channel and exceeds cap on the 2nd channel
    assert_eq!(
        multi_store
            .observe_identity(&devices, &sender_id, None, &e2, None)
            .unwrap(),
        rusty_tak::emergency::ObserveOutcome::Activated(1)
    );
    let after_cap = rusty_tak::audit::recent(rusty_tak::audit::Filter {
        event: Some("emergency"),
        outcome: Some("capacity_exceeded"),
        actor: Some("peer"),
        limit: 50,
    });
    assert!(
        after_cap
            .entries
            .iter()
            .any(|e| e.seq > before && e.identity == sender_id),
        "expected capacity_exceeded audit record when partial multi-channel send hits cap"
    );
}
