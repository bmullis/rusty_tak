//! Integration tests for RT-42 (Wave 3 of ADR-0004):
//! - CoT `<detail><track speed="..." course="..."/>` and `<detail><status battery="..."/>`
//!   parsing from BOTH inbound XML and TAK Protocol v1 binary protobuf messages
//!   (both typed protobuf `Detail.track`/`Detail.status` and `Detail.xml_detail`).
//! - Strict finite bounds validation (`speedMps` 0..=5000, `courseDeg` 0..=360 with
//!   360 -> 0 normalization, `batteryPct` 0..=100 integer or rounded finite float)
//!   while safely ignoring malformed values without rejecting the CoT event.
//! - Exposure of optional `speedMps`, `courseDeg`, `batteryPct` on authorized tracks
//!   in BOTH `GET /map/api/tracks` and `GET /map/api/events` SSE payloads while
//!   enforcing strict `receive` (`OUT`) channel isolation and revocation removal.

use prost::Message as _;
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, KeyUsagePurpose,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use rusty_tak::device;
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    process::{Child, Command, Output, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

// Minimal TAK Protocol v1 wire schema matching src/tak_proto.rs to test native
// typed protobuf Detail.status (tag 5) and Detail.track (tag 7) messages.
#[derive(Clone, PartialEq, prost::Message)]
struct WireTakMessage {
    #[prost(message, optional, tag = "2")]
    cot_event: Option<WireCotEvent>,
}

#[derive(Clone, PartialEq, prost::Message)]
struct WireCotEvent {
    #[prost(string, tag = "1")]
    r#type: String,
    #[prost(string, tag = "5")]
    uid: String,
    #[prost(uint64, tag = "6")]
    send_time: u64,
    #[prost(uint64, tag = "7")]
    start_time: u64,
    #[prost(uint64, tag = "8")]
    stale_time: u64,
    #[prost(string, tag = "9")]
    how: String,
    #[prost(double, tag = "10")]
    lat: f64,
    #[prost(double, tag = "11")]
    lon: f64,
    #[prost(double, tag = "12")]
    hae: f64,
    #[prost(double, tag = "13")]
    ce: f64,
    #[prost(double, tag = "14")]
    le: f64,
    #[prost(message, optional, tag = "15")]
    detail: Option<WireDetail>,
}

#[derive(Clone, PartialEq, prost::Message)]
struct WireDetail {
    #[prost(string, tag = "1")]
    xml_detail: String,
    #[prost(message, optional, tag = "2")]
    contact: Option<WireContact>,
    #[prost(message, optional, tag = "5")]
    status: Option<WireStatus>,
    #[prost(message, optional, tag = "7")]
    track: Option<WireTrack>,
}

#[derive(Clone, PartialEq, prost::Message)]
struct WireContact {
    #[prost(string, tag = "1")]
    endpoint: String,
    #[prost(string, tag = "2")]
    callsign: String,
}

#[derive(Clone, PartialEq, prost::Message)]
struct WireStatus {
    #[prost(uint32, tag = "1")]
    battery: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
struct WireTrack {
    #[prost(double, tag = "1")]
    speed: f64,
    #[prost(double, tag = "2")]
    course: f64,
}

fn encode_tak_v1_frame(msg: &WireTakMessage) -> Vec<u8> {
    let len = msg.encoded_len();
    let mut frame = vec![0xbf];
    let mut rem = len;
    while rem >= 128 {
        frame.push((rem as u8 & 127) | 128);
        rem >>= 7;
    }
    frame.push(rem as u8);
    msg.encode(&mut frame).unwrap();
    frame
}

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

fn zulu(offset_secs: i64) -> String {
    (OffsetDateTime::now_utc() + time::Duration::seconds(offset_secs))
        .format(&Rfc3339)
        .unwrap()
}

fn now_millis(offset_secs: i64) -> u64 {
    let dt = OffsetDateTime::now_utc() + time::Duration::seconds(offset_secs);
    u64::try_from(dt.unix_timestamp_nanos() / 1_000_000).unwrap()
}

struct HttpResponse {
    status: u16,
    body: Vec<u8>,
}

impl HttpResponse {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "invalid JSON ({e}) status={} body={}",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }
}

struct SseClient {
    status: u16,
    reader: BufReader<StreamOwned<ClientConnection, TcpStream>>,
}

#[derive(Debug)]
struct SseEvent {
    event: String,
    data: Value,
}

impl SseClient {
    fn connect(addr: SocketAddr, config: Arc<ClientConfig>) -> Self {
        let socket = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut tls = StreamOwned::new(
            ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap(),
            socket,
        );
        let req = format!(
            "GET /map/api/events HTTP/1.1\r\nHost: localhost:{}\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n",
            addr.port()
        );
        tls.write_all(req.as_bytes()).unwrap();
        tls.flush().unwrap();

        let mut reader = BufReader::new(tls);
        let mut status_line = String::new();
        reader.read_line(&mut status_line).unwrap();
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or_else(|| panic!("invalid status line: {status_line:?}"));

        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.trim_end_matches(['\r', '\n']).is_empty() {
                break;
            }
        }
        Self { status, reader }
    }

    fn next_event(&mut self, timeout: Duration) -> Result<Option<SseEvent>, std::io::Error> {
        let deadline = Instant::now() + timeout;
        let mut event_name = String::new();
        let mut data_lines = Vec::new();
        loop {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "timed out waiting for SSE event",
                ));
            };
            self.reader
                .get_mut()
                .sock
                .set_read_timeout(Some(left.max(Duration::from_millis(50))))?;
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => return Ok(None),
                Ok(_) => {
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    if trimmed.is_empty() {
                        if !data_lines.is_empty() {
                            let joined = data_lines.join("\n");
                            let data: Value = serde_json::from_str(&joined).unwrap();
                            return Ok(Some(SseEvent {
                                event: if event_name.is_empty() {
                                    "message".to_owned()
                                } else {
                                    event_name
                                },
                                data,
                            }));
                        }
                        event_name.clear();
                        continue;
                    }
                    if trimmed.starts_with(':') {
                        continue;
                    }
                    if let Some(rest) = trimmed.strip_prefix("event:") {
                        event_name = rest.trim().to_owned();
                    } else if let Some(rest) = trimmed.strip_prefix("data:") {
                        data_lines.push(rest.trim_start().to_owned());
                    }
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                    ) =>
                {
                    return Ok(None);
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn wait_for_snapshot(
        &mut self,
        timeout: Duration,
        predicate: impl Fn(&Value) -> bool,
    ) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for matching SSE snapshot");
            match self.next_event(left).unwrap() {
                Some(ev) if ev.event == "snapshot" && predicate(&ev.data) => return ev.data,
                Some(_) => continue,
                None => panic!("SSE stream closed before matching snapshot arrived"),
            }
        }
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    root: Certificate,
    issuer: Issuer<'static, KeyPair>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("rt-42-telemetry-")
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
        for ch in ["ops", "secret"] {
            fixture.cli(&[
                "channel",
                "create",
                "--store",
                "devices.sqlite",
                "--name",
                ch,
            ]);
        }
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

    fn device(&self, name: &str) -> (Certificate, KeyPair, String) {
        let (cert, key) = leaf(&self.issuer, false);
        let cert_name = format!("{name}.pem");
        let key_name = format!("{name}.key");
        fs::write(self.dir.path().join(&cert_name), cert.pem()).unwrap();
        fs::write(self.dir.path().join(&key_name), key.serialize_pem()).unwrap();
        let id = self.cli(&[
            "device",
            "create",
            "--store",
            "devices.sqlite",
            "--cert",
            &cert_name,
        ]);
        let _ = device::identity(cert.der());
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

    fn client_config(&self, identity: &(Certificate, KeyPair, String)) -> Arc<ClientConfig> {
        let mut roots = RootCertStore::empty();
        roots.add(self.root.der().clone()).unwrap();
        let (cert, key, _) = identity;
        Arc::new(
            ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_client_auth_cert(
                    vec![cert.der().clone()],
                    PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
                )
                .unwrap(),
        )
    }

    fn spawn_server(&self, extra_args: &[&str]) -> RunningServer {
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
            .current_dir(self.dir.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let stderr_handle = thread::spawn(move || {
            let mut buf = String::new();
            let _ = BufReader::new(stderr).read_to_string(&mut buf);
            buf
        });

        let mut reader = BufReader::new(stdout);
        let mut cot_addr = None;
        let mut map_addr = None;
        for _ in 0..2 {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Listening on ") {
                cot_addr = Some(rest.parse().unwrap());
            } else if let Some(rest) = trimmed.strip_prefix("Browser map listening on ") {
                map_addr = Some(rest.parse().unwrap());
            }
        }
        let stdout_handle = thread::spawn(move || {
            let mut drain = String::new();
            let _ = reader.read_to_string(&mut drain);
        });
        RunningServer {
            child,
            cot_addr: cot_addr.expect("cot_addr"),
            map_addr: map_addr.expect("map_addr"),
            stdout_handle: Some(stdout_handle),
            stderr_handle: Some(stderr_handle),
        }
    }
}

struct RunningServer {
    child: Child,
    cot_addr: SocketAddr,
    map_addr: SocketAddr,
    stdout_handle: Option<thread::JoinHandle<()>>,
    stderr_handle: Option<thread::JoinHandle<String>>,
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(h) = self.stdout_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.stderr_handle.take() {
            let stderr = h.join().unwrap_or_default();
            if thread::panicking() && !stderr.is_empty() {
                eprintln!("--- rusty-tak stderr ---\n{stderr}");
            }
        }
    }
}

fn https_get(addr: SocketAddr, config: Arc<ClientConfig>, path: &str) -> HttpResponse {
    let socket = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut tls = StreamOwned::new(
        ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap(),
        socket,
    );
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\r\n",
        addr.port()
    );
    tls.write_all(req.as_bytes()).unwrap();
    tls.flush().unwrap();

    let mut raw = Vec::new();
    let _ = tls.read_to_end(&mut raw);
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response header terminator");
    let head = std::str::from_utf8(&raw[..split]).unwrap();
    let status = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    HttpResponse {
        status,
        body: raw[split + 4..].to_vec(),
    }
}

fn publish_xml_events(addr: SocketAddr, config: Arc<ClientConfig>, events: &[String]) {
    let socket = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut tls = StreamOwned::new(
        ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap(),
        socket,
    );
    for event in events {
        tls.write_all(event.as_bytes()).unwrap();
    }
    let now = zulu(0);
    let stale = zulu(60);
    let ping = format!(
        r#"<event version="2.0" uid="tel-ping" type="t-x-c-t" how="m-g" time="{now}" start="{now}" stale="{stale}"><point lat="0" lon="0" hae="0" ce="0" le="0"/><detail/></event>"#
    );
    tls.write_all(ping.as_bytes()).unwrap();
    tls.flush().unwrap();

    let mut echo = Vec::new();
    let mut buf = [0u8; 4096];
    while !echo
        .windows(ping.len())
        .any(|window| window == ping.as_bytes())
    {
        let n = tls.read(&mut buf).unwrap();
        assert!(n > 0, "disconnected before heartbeat echo");
        echo.extend_from_slice(&buf[..n]);
    }
}

fn read_xml_event_from_stream(
    reader: &mut rusty_tak::encoding::Reader<&mut StreamOwned<ClientConnection, TcpStream>>,
) -> Vec<u8> {
    reader.next_event().unwrap().expect("expected CoT frame")
}

fn publish_tak_v1_frames(addr: SocketAddr, config: Arc<ClientConfig>, frames: &[Vec<u8>]) {
    let socket = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut tls = StreamOwned::new(
        ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap(),
        socket,
    );

    // 1. Read server's TAK Protocol v1 support advertisement (t-x-takp-v)
    {
        let mut reader = rusty_tak::encoding::Reader::new(&mut tls, rusty_tak::MAX_EVENT_BYTES);
        let offer = read_xml_event_from_stream(&mut reader);
        assert!(
            std::str::from_utf8(&offer)
                .unwrap()
                .contains("TakProtocolSupport"),
            "expected TakProtocolSupport offer"
        );
    }

    // 2. Request TAK Protocol v1 (t-x-takp-q)
    let now = zulu(0);
    let stale = zulu(60);
    let req = format!(
        r#"<event version="2.0" uid="takv1-req" type="t-x-takp-q" how="m-g" time="{now}" start="{now}" stale="{stale}"><point lat="0" lon="0" hae="0" ce="0" le="0"/><detail><TakControl><TakRequest version="1"/></TakControl></detail></event>"#
    );
    tls.write_all(req.as_bytes()).unwrap();
    tls.flush().unwrap();

    // 3. Read TakResponse status="true" and switch to protobuf framing
    let mut reader = rusty_tak::encoding::Reader::new(&mut tls, rusty_tak::MAX_EVENT_BYTES);
    let resp = read_xml_event_from_stream(&mut reader);
    assert!(
        std::str::from_utf8(&resp)
            .unwrap()
            .contains(r#"status="true""#),
        "expected TakResponse status=true, got {}",
        String::from_utf8_lossy(&resp)
    );
    drop(reader);

    // 4. Send binary TAK Protocol v1 frames followed by a protobuf heartbeat ping
    for frame in frames {
        tls.write_all(frame).unwrap();
    }
    let ping_msg = WireTakMessage {
        cot_event: Some(WireCotEvent {
            r#type: "t-x-c-t".into(),
            uid: "pb-tel-ping".into(),
            send_time: now_millis(0),
            start_time: now_millis(0),
            stale_time: now_millis(60),
            how: "m-g".into(),
            lat: 0.0,
            lon: 0.0,
            hae: 0.0,
            ce: 0.0,
            le: 0.0,
            detail: None,
        }),
    };
    tls.write_all(&encode_tak_v1_frame(&ping_msg)).unwrap();
    tls.flush().unwrap();

    // 5. Wait for protobuf heartbeat echo to confirm all preceding frames were observed
    let mut pb_reader = rusty_tak::encoding::Reader::new(&mut tls, rusty_tak::MAX_EVENT_BYTES);
    pb_reader.use_protobuf();
    loop {
        let echoed = pb_reader.next_event().unwrap().expect("expected pb echo");
        if std::str::from_utf8(&echoed)
            .unwrap()
            .contains(r#"uid="pb-tel-ping""#)
        {
            break;
        }
    }
}

fn tracks_by_uid(snapshot: &Value) -> HashMap<String, Value> {
    snapshot["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["uid"].as_str().unwrap().to_owned(), t.clone()))
        .collect()
}

#[test]
fn xml_telemetry_parsing_bounds_sse_and_channel_isolation() {
    let fixture = Fixture::new();
    let ops_sender = fixture.device("ops-sender");
    let secret_sender = fixture.device("secret-sender");
    let ops_viewer = fixture.device("ops-viewer");
    let dual_viewer = fixture.device("dual-viewer");

    fixture.grant(&ops_sender.2, "ops", "send");
    fixture.grant(&secret_sender.2, "secret", "send");
    fixture.grant(&ops_viewer.2, "ops", "receive");
    fixture.grant(&dual_viewer.2, "ops", "receive");
    fixture.grant(&dual_viewer.2, "secret", "receive");

    let server = fixture.spawn_server(&[]);
    let ops_viewer_cfg = fixture.client_config(&ops_viewer);
    let dual_viewer_cfg = fixture.client_config(&dual_viewer);

    let mut ops_sse = SseClient::connect(server.map_addr, ops_viewer_cfg.clone());
    assert_eq!(ops_sse.status, 200);
    let mut dual_sse = SseClient::connect(server.map_addr, dual_viewer_cfg.clone());
    assert_eq!(dual_sse.status, 200);

    let now = zulu(0);
    let stale = zulu(300);

    publish_xml_events(
        server.cot_addr,
        fixture.client_config(&ops_sender),
        &[
            format!(
                r#"<event version="2.0" uid="xml-valid" type="a-f-G-U-C" how="m-g" time="{now}" start="{now}" stale="{stale}"><point lat="35.01" lon="-109.99" hae="0" ce="10" le="10"/><detail><contact callsign="ALPHA-1"/><track speed="14.25" course="275.5"/><status battery="18"/></detail></event>"#
            ),
            format!(
                r#"<event version="2.0" uid="xml-norm" type="a-f-G-U-C" how="m-g" time="{now}" start="{now}" stale="{stale}"><point lat="35.02" lon="-109.98" hae="0" ce="10" le="10"/><detail><contact callsign="BRAVO-2"/><track speed="0.0" course="360.0"/><status battery="85.6"/></detail></event>"#
            ),
            format!(
                r#"<event version="2.0" uid="xml-malformed" type="a-f-G" how="m-g" time="{now}" start="{now}" stale="{stale}"><point lat="35.03" lon="-109.97" hae="0" ce="10" le="10"/><detail><contact callsign="CHARLIE-3"/><track speed="NaN" course="-12.0"/><status battery="150"/></detail></event>"#
            ),
            format!(
                r#"<event version="2.0" uid="xml-partial" type="a-f-G" how="m-g" time="{now}" start="{now}" stale="{stale}"><point lat="35.04" lon="-109.96" hae="0" ce="10" le="10"/><detail><contact callsign="DELTA-4"/><track speed="5000.5" course="90"/><status battery="-3"/></detail></event>"#
            ),
            format!(
                r#"<event version="2.0" uid="xml-plain" type="a-u-G" how="m-g" time="{now}" start="{now}" stale="{stale}"><point lat="35.05" lon="-109.95" hae="0" ce="10" le="10"/><detail><contact callsign="ECHO-5"/></detail></event>"#
            ),
        ],
    );
    publish_xml_events(
        server.cot_addr,
        fixture.client_config(&secret_sender),
        &[format!(
            r#"<event version="2.0" uid="xml-secret" type="a-h-A-M-F" how="m-g" time="{now}" start="{now}" stale="{stale}"><point lat="35.06" lon="-109.94" hae="0" ce="10" le="10"/><detail><contact callsign="SECRET-1"/><track speed="25.0" course="180.0"/><status battery="12"/></detail></event>"#
        )],
    );

    // Wait for SSE snapshots on both viewers
    let ops_sse_snap = ops_sse.wait_for_snapshot(Duration::from_secs(5), |s| {
        s["tracks"].as_array().is_some_and(|a| a.len() == 5)
    });
    let dual_sse_snap = dual_sse.wait_for_snapshot(Duration::from_secs(5), |s| {
        s["tracks"].as_array().is_some_and(|a| a.len() == 6)
    });

    // Also fetch GET /map/api/tracks for both viewers
    let ops_rest = https_get(server.map_addr, ops_viewer_cfg.clone(), "/map/api/tracks");
    assert_eq!(ops_rest.status, 200);
    let dual_rest = https_get(server.map_addr, dual_viewer_cfg.clone(), "/map/api/tracks");
    assert_eq!(dual_rest.status, 200);

    for snap in [&ops_sse_snap, &ops_rest.json()] {
        let map = tracks_by_uid(snap);
        assert_eq!(map.len(), 5);
        assert!(!map.contains_key("xml-secret"));

        let valid = &map["xml-valid"];
        assert_eq!(valid["speedMps"], 14.25);
        assert_eq!(valid["courseDeg"], 275.5);
        assert_eq!(valid["batteryPct"], 18);

        let norm = &map["xml-norm"];
        assert_eq!(norm["speedMps"], 0.0);
        assert_eq!(norm["courseDeg"], 0.0);
        assert_eq!(norm["batteryPct"], 86);

        let malformed = &map["xml-malformed"];
        assert!(malformed.get("speedMps").is_none());
        assert!(malformed.get("courseDeg").is_none());
        assert!(malformed.get("batteryPct").is_none());

        let partial = &map["xml-partial"];
        assert!(partial.get("speedMps").is_none());
        assert_eq!(partial["courseDeg"], 90.0);
        assert!(partial.get("batteryPct").is_none());

        let plain = &map["xml-plain"];
        assert!(plain.get("speedMps").is_none());
        assert!(plain.get("courseDeg").is_none());
        assert!(plain.get("batteryPct").is_none());
    }

    for snap in [&dual_sse_snap, &dual_rest.json()] {
        let map = tracks_by_uid(snap);
        assert_eq!(map.len(), 6);
        let secret = &map["xml-secret"];
        assert_eq!(secret["speedMps"], 25.0);
        assert_eq!(secret["courseDeg"], 180.0);
        assert_eq!(secret["batteryPct"], 12);
    }

    // Revoke dual_viewer's receive grant on secret -> SSE and REST immediately drop xml-secret
    fixture.grant(&dual_viewer.2, "secret", "none");
    let post_revoke_sse = dual_sse.wait_for_snapshot(Duration::from_secs(5), |s| {
        s["tracks"]
            .as_array()
            .is_some_and(|a| !a.iter().any(|t| t["uid"] == "xml-secret"))
    });
    assert_eq!(post_revoke_sse["tracks"].as_array().unwrap().len(), 5);
    let post_revoke_rest = https_get(server.map_addr, dual_viewer_cfg, "/map/api/tracks");
    assert_eq!(post_revoke_rest.status, 200);
    assert!(!tracks_by_uid(&post_revoke_rest.json()).contains_key("xml-secret"));
}

#[test]
fn tak_v1_typed_and_xml_detail_telemetry_with_channel_isolation() {
    let fixture = Fixture::new();
    let ops_sender = fixture.device("pb-ops-sender");
    let secret_sender = fixture.device("pb-secret-sender");
    let ops_viewer = fixture.device("pb-ops-viewer");
    let dual_viewer = fixture.device("pb-dual-viewer");

    fixture.grant(&ops_sender.2, "ops", "send");
    fixture.grant(&secret_sender.2, "secret", "send");
    fixture.grant(&ops_viewer.2, "ops", "receive");
    fixture.grant(&dual_viewer.2, "ops", "receive");
    fixture.grant(&dual_viewer.2, "secret", "receive");

    let server = fixture.spawn_server(&["--encoding", "tak-v1"]);
    let ops_viewer_cfg = fixture.client_config(&ops_viewer);
    let dual_viewer_cfg = fixture.client_config(&dual_viewer);

    let mut ops_sse = SseClient::connect(server.map_addr, ops_viewer_cfg.clone());
    assert_eq!(ops_sse.status, 200);
    let mut dual_sse = SseClient::connect(server.map_addr, dual_viewer_cfg.clone());
    assert_eq!(dual_sse.status, 200);

    let send_ms = now_millis(0);
    let stale_ms = now_millis(300);

    // 1. Typed protobuf Detail.track + Detail.status (valid + 360 -> 0 normalization)
    let pb_typed = encode_tak_v1_frame(&WireTakMessage {
        cot_event: Some(WireCotEvent {
            r#type: "a-f-G-U-C-I".into(),
            uid: "pb-typed".into(),
            send_time: send_ms,
            start_time: send_ms,
            stale_time: stale_ms,
            how: "m-g".into(),
            lat: 35.01,
            lon: -110.0,
            hae: 0.0,
            ce: 10.0,
            le: 10.0,
            detail: Some(WireDetail {
                xml_detail: String::new(),
                contact: Some(WireContact {
                    endpoint: String::new(),
                    callsign: "PB-ALPHA".into(),
                }),
                status: Some(WireStatus { battery: 19 }),
                track: Some(WireTrack {
                    speed: 22.5,
                    course: 360.0,
                }),
            }),
        }),
    });

    // 2. Typed protobuf with malformed NaN speed and out-of-range battery > 100
    let pb_malformed = encode_tak_v1_frame(&WireTakMessage {
        cot_event: Some(WireCotEvent {
            r#type: "a-f-G".into(),
            uid: "pb-malformed".into(),
            send_time: send_ms,
            start_time: send_ms,
            stale_time: stale_ms,
            how: "m-g".into(),
            lat: 35.02,
            lon: -110.01,
            hae: 0.0,
            ce: 10.0,
            le: 10.0,
            detail: Some(WireDetail {
                xml_detail: String::new(),
                contact: Some(WireContact {
                    endpoint: String::new(),
                    callsign: "PB-BAD".into(),
                }),
                status: Some(WireStatus { battery: 120 }),
                track: Some(WireTrack {
                    speed: f64::NAN,
                    course: 135.0,
                }),
            }),
        }),
    });

    // 3. Protobuf carrying <track> and <status> inside xmlDetail via rusty_tak::encoding::to_protobuf
    let now = zulu(0);
    let stale = zulu(300);
    let xml_for_pb = format!(
        r#"<event version="2.0" uid="pb-xml-detail" type="a-n-S" how="m-g" time="{now}" start="{now}" stale="{stale}"><point lat="35.03" lon="-110.02" hae="0" ce="10" le="10"/><detail><contact callsign="PB-XML"/><track speed="8.0" course="45.0"/><status battery="72"/></detail></event>"#
    );
    let pb_xml_detail =
        rusty_tak::encoding::to_protobuf(xml_for_pb.as_bytes(), rusty_tak::MAX_EVENT_BYTES)
            .unwrap();

    // 4. Secret-channel typed protobuf track
    let pb_secret = encode_tak_v1_frame(&WireTakMessage {
        cot_event: Some(WireCotEvent {
            r#type: "a-h-A-M-F".into(),
            uid: "pb-secret".into(),
            send_time: send_ms,
            start_time: send_ms,
            stale_time: stale_ms,
            how: "m-g".into(),
            lat: 35.04,
            lon: -110.03,
            hae: 0.0,
            ce: 10.0,
            le: 10.0,
            detail: Some(WireDetail {
                xml_detail: String::new(),
                contact: Some(WireContact {
                    endpoint: String::new(),
                    callsign: "PB-SECRET".into(),
                }),
                status: Some(WireStatus { battery: 10 }),
                track: Some(WireTrack {
                    speed: 40.0,
                    course: 270.0,
                }),
            }),
        }),
    });

    publish_tak_v1_frames(
        server.cot_addr,
        fixture.client_config(&ops_sender),
        &[pb_typed, pb_malformed, pb_xml_detail],
    );
    publish_tak_v1_frames(
        server.cot_addr,
        fixture.client_config(&secret_sender),
        &[pb_secret],
    );

    let ops_sse_snap = ops_sse.wait_for_snapshot(Duration::from_secs(5), |s| {
        s["tracks"].as_array().is_some_and(|a| a.len() == 3)
    });
    let dual_sse_snap = dual_sse.wait_for_snapshot(Duration::from_secs(5), |s| {
        s["tracks"].as_array().is_some_and(|a| a.len() == 4)
    });

    let ops_rest = https_get(server.map_addr, ops_viewer_cfg, "/map/api/tracks");
    assert_eq!(ops_rest.status, 200);
    let dual_rest = https_get(server.map_addr, dual_viewer_cfg, "/map/api/tracks");
    assert_eq!(dual_rest.status, 200);

    for snap in [&ops_sse_snap, &ops_rest.json()] {
        let map = tracks_by_uid(snap);
        assert_eq!(map.len(), 3);
        assert!(!map.contains_key("pb-secret"));

        let typed = &map["pb-typed"];
        assert_eq!(typed["label"], "PB-ALPHA");
        assert_eq!(typed["speedMps"], 22.5);
        assert_eq!(typed["courseDeg"], 0.0);
        assert_eq!(typed["batteryPct"], 19);

        let malformed = &map["pb-malformed"];
        assert_eq!(malformed["label"], "PB-BAD");
        assert!(malformed.get("speedMps").is_none());
        assert_eq!(malformed["courseDeg"], 135.0);
        assert!(malformed.get("batteryPct").is_none());

        let xml_detail = &map["pb-xml-detail"];
        assert_eq!(xml_detail["label"], "PB-XML");
        assert_eq!(xml_detail["speedMps"], 8.0);
        assert_eq!(xml_detail["courseDeg"], 45.0);
        assert_eq!(xml_detail["batteryPct"], 72);
    }

    for snap in [&dual_sse_snap, &dual_rest.json()] {
        let map = tracks_by_uid(snap);
        assert_eq!(map.len(), 4);
        let secret = &map["pb-secret"];
        assert_eq!(secret["speedMps"], 40.0);
        assert_eq!(secret["courseDeg"], 270.0);
        assert_eq!(secret["batteryPct"], 10);
    }
}
