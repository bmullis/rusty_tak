//! Integration tests for RT-31 optional loopback-only UDP CoT ingest bridge.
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
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{SocketAddr, TcpStream, UdpSocket},
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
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

struct Fixture {
    dir: tempfile::TempDir,
    root: Certificate,
    issuer: Issuer<'static, KeyPair>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("rt-31-udp-ingest-")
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

    fn disable(&self, id: &str) {
        self.cli(&["device", "disable", "--store", "devices.sqlite", "--id", id]);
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

    fn audit_log(&self) -> String {
        fs::read_to_string(self.dir.path().join("audit.log")).unwrap_or_default()
    }
}

struct RunningServer {
    child: Child,
    output: mpsc::Receiver<String>,
    cot_addr: SocketAddr,
    udp_addr: SocketAddr,
    map_addr: Option<SocketAddr>,
}

impl RunningServer {
    fn start(fixture: &Fixture, ingest_identity: &str, with_map: bool) -> Self {
        Self::start_with_args(fixture, ingest_identity, with_map, &[])
    }

    fn start_with_args(
        fixture: &Fixture,
        ingest_identity: &str,
        with_map: bool,
        extra_args: &[&str],
    ) -> Self {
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
            "--udp-ingest",
            "127.0.0.1:0",
            "--udp-ingest-identity",
            ingest_identity,
        ];
        if with_map {
            args.extend(["--map-bind", "127.0.0.1:0", "--map-assets", "assets"]);
        }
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
            for line in BufReader::new(stdout).lines() {
                if let Ok(line) = line {
                    if tx.send(line).is_err() {
                        break;
                    }
                } else {
                    break;
                }
            }
        });

        let mut cot_addr = None;
        let mut udp_addr = None;
        let mut map_addr = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while cot_addr.is_none() || udp_addr.is_none() || (with_map && map_addr.is_none()) {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for server listeners");
            let line = rx.recv_timeout(remaining).unwrap();
            if let Some(rest) = line.strip_prefix("Listening on ") {
                cot_addr = Some(rest.parse().unwrap());
            } else if let Some(rest) = line.strip_prefix("UDP CoT ingest listening on ") {
                udp_addr = Some(rest.parse().unwrap());
            } else if let Some(rest) = line.strip_prefix("Browser map listening on ") {
                map_addr = Some(rest.parse().unwrap());
            }
        }
        Self {
            child,
            output: rx,
            cot_addr: cot_addr.unwrap(),
            udp_addr: udp_addr.unwrap(),
            map_addr,
        }
    }

    fn connect(
        &self,
        fixture: &Fixture,
        identity: &(Certificate, KeyPair, String),
    ) -> StreamOwned<ClientConnection, TcpStream> {
        let socket = TcpStream::connect(self.cot_addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        StreamOwned::new(
            ClientConnection::new(
                fixture.client_config(identity),
                ServerName::try_from("localhost").unwrap(),
            )
            .unwrap(),
            socket,
        )
    }

    fn ready(&self, stream: &mut StreamOwned<ClientConnection, TcpStream>) {
        let heartbeat = b"<event type=\"t-x-c-t\" uid=\"ready\"/>";
        stream.write_all(heartbeat).unwrap();
        stream.flush().unwrap();
        let mut reply = vec![0; heartbeat.len()];
        stream.read_exact(&mut reply).unwrap();
        assert_eq!(reply, heartbeat);
        assert_eq!(
            self.output.recv_timeout(Duration::from_secs(3)).unwrap(),
            format!("Accepted CoT event ({} bytes)", heartbeat.len())
        );
    }

    fn map_tracks(&self, fixture: &Fixture, viewer: &(Certificate, KeyPair, String)) -> Value {
        let map_addr = self.map_addr.expect("map listener not started");
        let socket = TcpStream::connect(map_addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut stream = StreamOwned::new(
            ClientConnection::new(
                fixture.client_config(viewer),
                ServerName::try_from("localhost").unwrap(),
            )
            .unwrap(),
            socket,
        );
        let req = format!(
            "GET /map/api/tracks HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\r\n",
            map_addr.port()
        );
        stream.write_all(req.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut response = Vec::new();
        let _ = stream.read_to_end(&mut response);
        let text = String::from_utf8(response).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200"), "unexpected head: {head}");
        serde_json::from_str(body).unwrap()
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn fresh_cot(uid: &str, callsign: &str, lat: f64, lon: f64, extra_detail: &str) -> String {
    let now = OffsetDateTime::now_utc();
    let stale = now + time::Duration::minutes(5);
    let now_s = now.format(&Rfc3339).unwrap();
    let stale_s = stale.format(&Rfc3339).unwrap();
    format!(
        r#"<event version="2.0" uid="{uid}" type="a-f-G-U-C" how="m-g" time="{now_s}" start="{now_s}" stale="{stale_s}"><point lat="{lat:.6}" lon="{lon:.6}" hae="100.0" ce="10.0" le="10.0"/><detail><contact callsign="{callsign}"/>{extra_detail}</detail></event>"#
    )
}

fn wait_for_audit_count(fixture: &Fixture, needle: &str, expected: usize) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let log = fixture.audit_log();
        let count = log
            .lines()
            .filter(|l| l.starts_with("audit_v1 ") && l.contains(needle))
            .count();
        if count >= expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {expected} occurrences of `{needle}` in audit log (saw {count}):\n{log}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn assert_no_data(stream: &mut StreamOwned<ClientConnection, TcpStream>) {
    stream
        .sock
        .set_read_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    let mut byte = [0u8; 1];
    let err = stream.read(&mut byte).unwrap_err();
    assert!(
        matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
        "expected no delivery, got error: {err}"
    );
    stream
        .sock
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
}

#[test]
fn startup_rejects_non_loopback_and_missing_or_invalid_udp_flags() {
    let fixture = Fixture::new();
    let (_, _, sensor_id) = fixture.register_device("sensor");
    let base = [
        "--bind",
        "127.0.0.1:0",
        "--cert",
        "server.pem",
        "--key",
        "key.pem",
        "--client-ca",
        "ca.pem",
    ];

    // Non-loopback IPv4 and IPv6 addresses must be rejected at startup.
    for addr in ["0.0.0.0:8087", "192.0.2.10:8087", "[::]:8087"] {
        let mut args = base.to_vec();
        args.extend([
            "--device-store",
            "devices.sqlite",
            "--udp-ingest",
            addr,
            "--udp-ingest-identity",
            &sensor_id,
        ]);
        let output = fixture.run_bin(&args);
        assert!(!output.status.success(), "should reject {addr}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("loopback"),
            "expected loopback error for {addr}, got: {stderr}"
        );
    }

    // Missing --udp-ingest-identity
    {
        let mut args = base.to_vec();
        args.extend([
            "--device-store",
            "devices.sqlite",
            "--udp-ingest",
            "127.0.0.1:0",
        ]);
        let output = fixture.run_bin(&args);
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--udp-ingest-identity"), "got: {stderr}");
    }

    // Missing --udp-ingest
    {
        let mut args = base.to_vec();
        args.extend([
            "--device-store",
            "devices.sqlite",
            "--udp-ingest-identity",
            &sensor_id,
        ]);
        let output = fixture.run_bin(&args);
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--udp-ingest"), "got: {stderr}");
    }

    // Missing --device-store
    {
        let mut args = base.to_vec();
        args.extend([
            "--udp-ingest",
            "127.0.0.1:0",
            "--udp-ingest-identity",
            &sensor_id,
        ]);
        let output = fixture.run_bin(&args);
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--device-store"), "got: {stderr}");
    }

    // Malformed --udp-ingest-identity
    for bad_id in ["not-hex", &sensor_id.to_uppercase()] {
        let mut args = base.to_vec();
        args.extend([
            "--device-store",
            "devices.sqlite",
            "--udp-ingest",
            "127.0.0.1:0",
            "--udp-ingest-identity",
            bad_id,
        ]);
        let output = fixture.run_bin(&args);
        assert!(!output.status.success(), "should reject {bad_id}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("invalid --udp-ingest-identity"),
            "got: {stderr}"
        );
    }
}

#[test]
fn authorized_udp_relays_to_channel_recipients_and_browser_map_not_outsiders() {
    let fixture = Fixture::new();
    let (_, _, sensor_id) = fixture.register_device("sensor");
    let ops_receiver = fixture.register_device("ops_receiver");
    let outsider = fixture.register_device("outsider");

    fixture.grant(&sensor_id, "ops", "send");
    fixture.grant(&ops_receiver.2, "ops", "receive");
    fixture.grant(&outsider.2, "other", "receive");

    let server = RunningServer::start(&fixture, &sensor_id, true);
    let mut rx_ops = server.connect(&fixture, &ops_receiver);
    let mut rx_other = server.connect(&fixture, &outsider);
    server.ready(&mut rx_ops);
    server.ready(&mut rx_other);

    wait_for_audit_count(
        &fixture,
        &format!("event=udp_ingest outcome=started actor=server identity={sensor_id}"),
        1,
    );

    let extra = r#"<adsb icao="ab12cd" squawk="1200"/>"#;
    let cot = fresh_cot(
        "udp-sensor-001",
        "ADS-B-ALPHA",
        35.123456,
        -109.654321,
        extra,
    );
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    sender
        .send_to(format!("{cot}\n").as_bytes(), server.udp_addr)
        .unwrap();

    // Authorized mTLS receiver receives exact CoT XML preserving unknown <detail>.
    let mut received = vec![0u8; cot.len()];
    rx_ops.read_exact(&mut received).unwrap();
    assert_eq!(received, cot.as_bytes());
    assert!(String::from_utf8_lossy(&received).contains(extra));

    // Outsider on another channel receives nothing.
    assert_no_data(&mut rx_other);

    // Browser map API exposes the UDP-ingested track to authorized viewer only.
    let ops_tracks = server.map_tracks(&fixture, &ops_receiver);
    let tracks = ops_tracks["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0]["uid"], "udp-sensor-001");
    assert_eq!(tracks[0]["label"], "ADS-B-ALPHA");
    assert_eq!(tracks[0]["current"], true);

    let other_tracks = server.map_tracks(&fixture, &outsider);
    assert!(other_tracks["tracks"].as_array().unwrap().is_empty());

    // Audit log records accepted ingest without leaking payload data.
    wait_for_audit_count(
        &fixture,
        &format!("event=udp_ingest outcome=accepted actor=server identity={sensor_id}"),
        1,
    );
    let log = fixture.audit_log();
    for secret in [
        "udp-sensor-001",
        "ADS-B-ALPHA",
        "35.123456",
        "-109.654321",
        "ab12cd",
        "<event",
    ] {
        assert!(!log.contains(secret), "audit log leaked `{secret}`:\n{log}");
    }
}

#[test]
fn revoking_send_grant_or_disabling_identity_immediately_denies_udp_ingest() {
    let fixture = Fixture::new();
    let (_, _, sensor_id) = fixture.register_device("sensor");
    let ops_receiver = fixture.register_device("ops_receiver");

    fixture.grant(&sensor_id, "ops", "send");
    fixture.grant(&ops_receiver.2, "ops", "receive");

    let server = RunningServer::start(&fixture, &sensor_id, true);
    let mut rx_ops = server.connect(&fixture, &ops_receiver);
    server.ready(&mut rx_ops);

    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();

    // 1. Initially authorized -> delivers.
    let cot1 = fresh_cot("udp-revoke-1", "GATEWAY-1", 35.01, -109.99, "");
    sender.send_to(cot1.as_bytes(), server.udp_addr).unwrap();
    let mut buf = vec![0u8; cot1.len()];
    rx_ops.read_exact(&mut buf).unwrap();
    assert_eq!(buf, cot1.as_bytes());
    wait_for_audit_count(&fixture, "event=udp_ingest outcome=accepted", 1);
    assert_eq!(
        server.map_tracks(&fixture, &ops_receiver)["tracks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // 2. Revoke send grant (receive-only is not sufficient to send) -> denied immediately.
    fixture.grant(&sensor_id, "ops", "receive");
    let cot2 = fresh_cot("udp-revoke-2", "GATEWAY-2", 35.02, -109.98, "");
    sender.send_to(cot2.as_bytes(), server.udp_addr).unwrap();
    wait_for_audit_count(&fixture, "event=udp_ingest outcome=denied", 1);
    assert_no_data(&mut rx_ops);
    assert!(
        server.map_tracks(&fixture, &ops_receiver)["tracks"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // 3. Re-grant send -> delivers again.
    fixture.grant(&sensor_id, "ops", "send");
    let cot3 = fresh_cot("udp-revoke-3", "GATEWAY-3", 35.03, -109.97, "");
    sender.send_to(cot3.as_bytes(), server.udp_addr).unwrap();
    let mut buf3 = vec![0u8; cot3.len()];
    rx_ops.read_exact(&mut buf3).unwrap();
    assert_eq!(buf3, cot3.as_bytes());
    wait_for_audit_count(&fixture, "event=udp_ingest outcome=accepted", 2);

    // 4. Disable the ingest identity -> denied immediately and hidden from browser map.
    fixture.disable(&sensor_id);
    let cot4 = fresh_cot("udp-revoke-4", "GATEWAY-4", 35.04, -109.96, "");
    sender.send_to(cot4.as_bytes(), server.udp_addr).unwrap();
    wait_for_audit_count(&fixture, "event=udp_ingest outcome=denied", 2);
    assert_no_data(&mut rx_ops);
    assert!(
        server.map_tracks(&fixture, &ops_receiver)["tracks"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn unregistered_identity_denies_udp_datagrams_fail_closed() {
    let fixture = Fixture::new();
    let ops_receiver = fixture.register_device("ops_receiver");
    fixture.grant(&ops_receiver.2, "ops", "receive");
    let unregistered_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    let server = RunningServer::start(&fixture, unregistered_id, false);
    let mut rx_ops = server.connect(&fixture, &ops_receiver);
    server.ready(&mut rx_ops);

    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    let cot = fresh_cot("udp-unreg-1", "UNREG", 35.05, -109.95, "");
    sender.send_to(cot.as_bytes(), server.udp_addr).unwrap();

    wait_for_audit_count(
        &fixture,
        &format!("event=udp_ingest outcome=denied actor=server identity={unregistered_id}"),
        1,
    );
    assert_no_data(&mut rx_ops);
}

#[test]
fn malformed_datagrams_are_audited_without_stopping_listener() {
    let fixture = Fixture::new();
    let (_, _, sensor_id) = fixture.register_device("sensor");
    let ops_receiver = fixture.register_device("ops_receiver");
    fixture.grant(&sensor_id, "ops", "send");
    fixture.grant(&ops_receiver.2, "ops", "receive");

    let server = RunningServer::start(&fixture, &sensor_id, false);
    let mut rx_ops = server.connect(&fixture, &ops_receiver);
    server.ready(&mut rx_ops);

    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    let bad_datagrams: &[&[u8]] = &[
        b"",
        b"not xml garbage",
        b"\xff\xfe\xfd",
        b"<event uid=\"truncated\"><point lat=\"35\" lon=\"-110\"/>",
        b"<other uid=\"wrong-root\"/>",
        b"<!DOCTYPE event><event uid=\"doctype\"/>",
        b"<event uid=\"one\"/><event uid=\"two\"/>",
    ];
    for payload in bad_datagrams {
        sender.send_to(payload, server.udp_addr).unwrap();
    }
    wait_for_audit_count(
        &fixture,
        "event=udp_ingest outcome=malformed",
        bad_datagrams.len(),
    );
    assert_no_data(&mut rx_ops);

    // Subsequent valid datagram still delivers cleanly.
    let cot = fresh_cot("udp-after-bad", "RECOVERED", 35.06, -109.94, "");
    sender.send_to(cot.as_bytes(), server.udp_addr).unwrap();
    let mut received = vec![0u8; cot.len()];
    rx_ops.read_exact(&mut received).unwrap();
    assert_eq!(received, cot.as_bytes());
    wait_for_audit_count(&fixture, "event=udp_ingest outcome=accepted", 1);
}

#[test]
fn serve_with_udp_ingest_joins_udp_thread_cleanly_on_shutdown() {
    let fixture = Fixture::new();
    let (_, _, sensor_id) = fixture.register_device("sensor");
    fixture.grant(&sensor_id, "ops", "send");
    let store = rusty_tak::device::Store::open(&fixture.dir.path().join("devices.sqlite")).unwrap();

    let (listener, config) = rusty_tak::listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &fixture.dir.path().join("server.pem"),
        &fixture.dir.path().join("key.pem"),
        &fixture.dir.path().join("ca.pem"),
    )
    .unwrap();
    let ingest =
        rusty_tak::udp_ingest::UdpIngest::bind("127.0.0.1:0".parse().unwrap(), sensor_id.clone())
            .unwrap();
    let udp_addr = ingest.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        rusty_tak::server::serve_with_udp_ingest(
            listener,
            config,
            Some(store),
            Default::default(),
            stopping,
            Default::default(),
            None,
            None,
            Some(ingest),
            |_, _| {},
            move |id, event| {
                let _ = tx.send((id.to_owned(), event.to_vec()));
            },
        )
    });

    let cot = fresh_cot("udp-shutdown-1", "SHUTDOWN-TEST", 35.07, -109.93, "");
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    sender.send_to(cot.as_bytes(), udp_addr).unwrap();
    let (observed_id, observed_event) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(observed_id, sensor_id);
    assert_eq!(observed_event, cot.as_bytes());

    // Send a malformed datagram too so we can confirm buffered vs stderr-only ring behavior.
    sender.send_to(b"not-xml", udp_addr).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let snap = rusty_tak::audit::recent(rusty_tak::audit::Filter {
            event: Some("udp_ingest"),
            outcome: Some("malformed"),
            actor: Some("server"),
            limit: 200,
        });
        if snap.entries.iter().any(|e| e.identity == sensor_id) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for malformed udp_ingest entry in audit ring buffer"
        );
        thread::sleep(Duration::from_millis(20));
    }

    stop.store(true, Ordering::Release);
    let (done_tx, done_rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = done_tx.send(handle.join().unwrap());
    });
    let result = done_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("server with UDP ingest did not stop cleanly");
    assert!(result.is_ok());
    assert!(Path::new(&fixture.dir.path().join("devices.sqlite")).exists());

    // Accepted UDP datagrams must emit to stderr only and never push into the
    // 500-entry Admin Console audit ring buffer, while lifecycle and error
    // events remain buffered.
    let accepted = rusty_tak::audit::recent(rusty_tak::audit::Filter {
        event: Some("udp_ingest"),
        outcome: Some("accepted"),
        actor: None,
        limit: 200,
    });
    assert!(
        !accepted.entries.iter().any(|e| e.identity == sensor_id),
        "accepted UDP datagrams must not be buffered in audit ring: {:?}",
        accepted.entries
    );
    for outcome in ["started", "malformed", "stopped"] {
        let snap = rusty_tak::audit::recent(rusty_tak::audit::Filter {
            event: Some("udp_ingest"),
            outcome: Some(outcome),
            actor: Some("server"),
            limit: 200,
        });
        assert!(
            snap.entries.iter().any(|e| e.identity == sensor_id),
            "expected buffered udp_ingest outcome={outcome} for {sensor_id}"
        );
    }
}

#[test]
fn reserved_shared_map_uids_are_dropped_and_heartbeats_are_not_relayed() {
    let fixture = Fixture::new();
    fixture.cli(&["point", "init", "--store", "points.sqlite"]);
    let (_, _, sensor_id) = fixture.register_device("sensor");
    let ops_receiver = fixture.register_device("ops_receiver");
    fixture.grant(&sensor_id, "ops", "send");
    fixture.grant(&ops_receiver.2, "ops", "receive");

    let server = RunningServer::start_with_args(
        &fixture,
        &sensor_id,
        true,
        &["--point-store", "points.sqlite"],
    );
    let mut rx_ops = server.connect(&fixture, &ops_receiver);
    server.ready(&mut rx_ops);

    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();

    // 1. Reserved shared map object UID (rt-map-object-*) must be dropped and audited.
    let spoofed = fresh_cot("rt-map-object-spoof-1", "SPOOFED-OBJ", 35.08, -109.92, "");
    sender.send_to(spoofed.as_bytes(), server.udp_addr).unwrap();
    wait_for_audit_count(
        &fixture,
        &format!("event=shared_map_object outcome=reserved_uid actor=peer identity={sensor_id}"),
        1,
    );
    assert_no_data(&mut rx_ops);
    assert!(
        server.map_tracks(&fixture, &ops_receiver)["tracks"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // 2. Keepalive heartbeat (t-x-c-t) must not be fanned out to other clients.
    let now = OffsetDateTime::now_utc();
    let stale = now + time::Duration::minutes(1);
    let heartbeat = format!(
        r#"<event version="2.0" uid="udp-heartbeat-1" type="t-x-c-t" how="h-g-i-g-o" time="{}" start="{}" stale="{}"><point lat="0.0" lon="0.0" hae="0.0" ce="9999999.0" le="9999999.0"/><detail/></event>"#,
        now.format(&Rfc3339).unwrap(),
        now.format(&Rfc3339).unwrap(),
        stale.format(&Rfc3339).unwrap(),
    );
    sender
        .send_to(heartbeat.as_bytes(), server.udp_addr)
        .unwrap();
    wait_for_audit_count(
        &fixture,
        &format!("event=udp_ingest outcome=accepted actor=server identity={sensor_id}"),
        1,
    );
    assert_no_data(&mut rx_ops);

    // 3. Normal CoT event afterward still relays cleanly to mTLS and browser map.
    let valid = fresh_cot("udp-normal-1", "NORMAL-TRACK", 35.09, -109.91, "");
    sender.send_to(valid.as_bytes(), server.udp_addr).unwrap();
    let mut received = vec![0u8; valid.len()];
    rx_ops.read_exact(&mut received).unwrap();
    assert_eq!(received, valid.as_bytes());
    let tracks = server.map_tracks(&fixture, &ops_receiver);
    let tracks = tracks["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0]["uid"], "udp-normal-1");
}
