//! Integration tests for RT-41 (Wave 2 of ADR-0004):
//! - Authenticated `GET /map/api/events` Server-Sent Events (mTLS auth, headers,
//!   sub-second track/shared-point/emergency/GeoChat push, directional channel
//!   isolation, channel shrinkage filtering, immediate post-revocation teardown,
//!   sanitized `audit_v1` `sse_stream` records with `actor=peer`, and dedicated
//!   `MAX_SSE_CLIENTS = 16` cap returning `503` without starving `/map/api/tracks`).
//! - Opt-in loopback-only `--metrics-bind <LOOPBACK:PORT>` rejecting non-loopback
//!   addresses even with `--allow-non-loopback-bind`, serving valid Prometheus
//!   text exposition (`0.0.4`) on `GET /metrics`, returning `405`/`404` on other
//!   methods/paths, exposing accurate aggregate counters with zero PII/fingerprints/
//!   callsigns/coordinates/paths/secrets, and never evicting the 500-entry
//!   in-memory audit ring on repeated scrapes.

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, KeyUsagePurpose,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use rusty_tak::device;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream, UdpSocket},
    process::{Child, Command, Output, Stdio},
    sync::Arc,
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

fn zulu(offset_secs: i64) -> String {
    (OffsetDateTime::now_utc() + time::Duration::seconds(offset_secs))
        .format(&Rfc3339)
        .unwrap()
}

struct HttpResponse {
    status: u16,
    headers: HashMap<String, String>,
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

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

struct SseClient {
    status: u16,
    headers: HashMap<String, String>,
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

        let mut headers = HashMap::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
            }
        }
        Self {
            status,
            headers,
            reader,
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// Read the next SSE event frame, returning `Ok(None)` on clean EOF/close.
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
                            let data: Value = serde_json::from_str(&joined)
                                .unwrap_or_else(|e| panic!("invalid SSE JSON ({e}): {joined:?}"));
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

    /// Wait for a clean TLS `close_notify` EOF (`Ok(0)`), failing on abrupt TCP
    /// reset/unexpected EOF or timeout.
    fn expect_clean_tls_eof(&mut self, timeout: Duration) {
        self.reader
            .get_mut()
            .sock
            .set_read_timeout(Some(timeout))
            .unwrap();
        let mut line = String::new();
        let bytes = self
            .reader
            .read_line(&mut line)
            .expect("expected clean TLS close_notify EOF, got I/O error");
        assert_eq!(
            bytes, 0,
            "expected clean TLS close_notify EOF, received extra data: {line:?}"
        );
    }

    fn next_named_event(&mut self, name: &str, timeout: Duration) -> SseEvent {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("timed out waiting for SSE event {name}"));
            match self.next_event(left).unwrap() {
                Some(ev) if ev.event == name => return ev,
                Some(_) => continue,
                None => panic!("SSE stream closed before receiving event {name}"),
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

    fn wait_for_chat(&mut self, timeout: Duration, predicate: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for matching SSE chat event");
            match self.next_event(left).unwrap() {
                Some(ev) if ev.event == "chat" && predicate(&ev.data) => return ev.data,
                Some(_) => continue,
                None => panic!("SSE stream closed before matching chat event arrived"),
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
            .prefix("rt-41-sse-metrics-")
            .tempdir()
            .unwrap();
        let (root, issuer) = ca();
        let (cert, key) = leaf(&issuer, true);
        fs::write(dir.path().join("server.pem"), cert.pem()).unwrap();
        fs::write(dir.path().join("key.pem"), key.serialize_pem()).unwrap();
        fs::write(dir.path().join("ca.pem"), root.pem()).unwrap();
        fs::write(dir.path().join("ca.key"), issuer.key().serialize_pem()).unwrap();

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

    fn device(&self, name: &str, register: bool) -> (Certificate, KeyPair, String) {
        let (cert, key) = leaf(&self.issuer, false);
        let cert_name = format!("{name}.pem");
        let key_name = format!("{name}.key");
        fs::write(self.dir.path().join(&cert_name), cert.pem()).unwrap();
        fs::write(self.dir.path().join(&key_name), key.serialize_pem()).unwrap();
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
        let expect_udp = extra_args.contains(&"--udp-ingest");
        let expect_fed = extra_args.contains(&"--federation-bind");
        let expect_health = extra_args.contains(&"--health-bind");
        let expect_metrics = extra_args.contains(&"--metrics-bind");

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
            let mut r = BufReader::new(stderr);
            let _ = r.read_to_string(&mut buf);
            buf
        });

        let mut reader = BufReader::new(stdout);
        let mut cot_addr = None;
        let mut map_addr = None;
        let mut udp_addr = None;
        let mut metrics_addr = None;
        let mut expected_lines = 2; // Listening on + Browser map listening on
        if expect_fed {
            expected_lines += 1;
        }
        if expect_udp {
            expected_lines += 1;
        }
        if expect_health {
            expected_lines += 1;
        }
        if expect_metrics {
            expected_lines += 1;
        }
        for _ in 0..expected_lines {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Listening on ") {
                cot_addr = Some(rest.parse().unwrap());
            } else if let Some(rest) = trimmed.strip_prefix("Browser map listening on ") {
                map_addr = Some(rest.parse().unwrap());
            } else if let Some(rest) = trimmed.strip_prefix("UDP CoT ingest listening on ") {
                udp_addr = Some(rest.parse().unwrap());
            } else if let Some(rest) = trimmed.strip_prefix("Metrics listening on ") {
                metrics_addr = Some(rest.parse().unwrap());
            }
        }
        let stdout_handle = thread::spawn(move || {
            let mut drain = String::new();
            let _ = reader.read_to_string(&mut drain);
        });

        RunningServer {
            child,
            cot_addr: cot_addr.expect("missing Listening on"),
            map_addr: map_addr.expect("missing Browser map listening on"),
            udp_addr,
            metrics_addr,
            stdout_handle: Some(stdout_handle),
            stderr_handle: Some(stderr_handle),
        }
    }
}

struct RunningServer {
    child: Child,
    cot_addr: SocketAddr,
    map_addr: SocketAddr,
    udp_addr: Option<SocketAddr>,
    metrics_addr: Option<SocketAddr>,
    stdout_handle: Option<thread::JoinHandle<()>>,
    stderr_handle: Option<thread::JoinHandle<String>>,
}

impl RunningServer {
    fn map_request(
        &self,
        config: Arc<ClientConfig>,
        method: &str,
        target: &str,
        body: Option<&[u8]>,
        same_origin: bool,
    ) -> HttpResponse {
        let socket = TcpStream::connect_timeout(&self.map_addr, Duration::from_secs(3)).unwrap();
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
        let payload = body.unwrap_or(&[]);
        let mut req = format!(
            "{method} {target} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n",
            self.map_addr.port()
        );
        if same_origin {
            req.push_str(&format!(
                "Origin: https://localhost:{}\r\nContent-Type: application/json\r\n",
                self.map_addr.port()
            ));
        }
        if body.is_some() {
            req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        tls.write_all(req.as_bytes()).unwrap();
        if !payload.is_empty() {
            tls.write_all(payload).unwrap();
        }
        tls.flush().unwrap();

        let mut raw = Vec::new();
        let _ = tls.read_to_end(&mut raw);
        let header_end = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap_or_else(|| {
                panic!(
                    "incomplete HTTP response: {:?}",
                    String::from_utf8_lossy(&raw)
                )
            });
        let head = std::str::from_utf8(&raw[..header_end]).unwrap();
        let mut lines = head.lines();
        let status_line = lines.next().unwrap();
        let status = status_line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
            }
        }
        HttpResponse {
            status,
            headers,
            body: raw[header_end + 4..].to_vec(),
        }
    }

    fn publish_cot(&self, config: Arc<ClientConfig>, event_xml: &str) {
        let ping = format!(
            r#"<event version="2.0" uid="ping-barrier" type="t-x-c-t" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="0" lon="0" hae="0" ce="0" le="0"/></event>"#,
            now = zulu(0),
            stale = zulu(120)
        );
        let socket = TcpStream::connect_timeout(&self.cot_addr, Duration::from_secs(3)).unwrap();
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
        tls.write_all(event_xml.as_bytes()).unwrap();
        tls.write_all(ping.as_bytes()).unwrap();
        tls.flush().unwrap();
        let mut reader = rusty_tak::CotReader::new(tls);
        loop {
            let frame = reader
                .next()
                .expect("disconnected before heartbeat echo")
                .unwrap();
            if frame == ping.as_bytes() {
                break;
            }
        }
    }

    fn wait_after_signal(mut self) -> (std::process::ExitStatus, String) {
        let exit = self.child.wait().expect("wait for rusty-tak exit");
        if let Some(h) = self.stdout_handle.take() {
            let _ = h.join();
        }
        let stderr = self
            .stderr_handle
            .take()
            .map(|h| h.join().unwrap_or_default())
            .unwrap_or_default();
        (exit, stderr)
    }

    fn stop_and_stderr(mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(h) = self.stdout_handle.take() {
            let _ = h.join();
        }
        self.stderr_handle
            .take()
            .map(|h| h.join().unwrap_or_default())
            .unwrap_or_default()
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(h) = self.stdout_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.stderr_handle.take() {
            let _ = h.join();
        }
    }
}

fn plain_http(addr: SocketAddr, raw: &str) -> HttpResponse {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    let end = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or_else(|| panic!("incomplete response: {:?}", String::from_utf8_lossy(&bytes)));
    let head = std::str::from_utf8(&bytes[..end]).unwrap();
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    HttpResponse {
        status,
        headers,
        body: bytes[end + 4..].to_vec(),
    }
}

fn wait_for_metrics_ready(addr: SocketAddr) -> HttpResponse {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(200)) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let _ = stream.write_all(b"GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
            let mut out = Vec::new();
            if stream.read_to_end(&mut out).is_ok()
                && String::from_utf8_lossy(&out).contains("rusty_tak_ready 1\n")
            {
                return plain_http(addr, "GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for /metrics ready"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

fn parse_metric_value(body: &str, metric_prefix: &str) -> Option<u64> {
    body.lines().find_map(|line| {
        let rest = line.strip_prefix(metric_prefix)?;
        if !rest.starts_with(' ') {
            return None;
        }
        rest.trim().parse::<u64>().ok()
    })
}

#[test]
fn sse_auth_push_channel_isolation_revocation_and_audit_records() {
    let fx = Fixture::new();
    fx.cli(&["point", "init", "--store", "points.sqlite"]);
    let ops_sender = fx.device("ops-sender", true);
    let secret_sender = fx.device("secret-sender", true);
    let ops_viewer = fx.device("ops-viewer", true);
    let dual_viewer = fx.device("dual-viewer", true);
    let unregistered = fx.device("unregistered", false);

    fx.grant(&ops_sender.2, "ops", "both");
    fx.grant(&secret_sender.2, "secret", "both");
    fx.grant(&ops_viewer.2, "ops", "both");
    fx.grant(&dual_viewer.2, "ops", "receive");
    fx.grant(&dual_viewer.2, "secret", "receive");

    let server = fx.spawn_server(&[
        "--point-store",
        "points.sqlite",
        "--emergency-store",
        "emergencies.sqlite",
    ]);

    // 1. Auth & method enforcement on /map/api/events
    let no_cert = server.map_request(
        fx.client_config(None),
        "GET",
        "/map/api/events",
        None,
        false,
    );
    assert_eq!(no_cert.status, 401);
    let unreg = server.map_request(
        fx.client_config(Some(&unregistered)),
        "GET",
        "/map/api/events",
        None,
        false,
    );
    assert_eq!(unreg.status, 403);
    let post = server.map_request(
        fx.client_config(Some(&ops_viewer)),
        "POST",
        "/map/api/events",
        Some(b"{}"),
        true,
    );
    assert_eq!(post.status, 405);

    // 2. Open authenticated SSE streams for ops_viewer and dual_viewer
    let mut ops_sse = SseClient::connect(server.map_addr, fx.client_config(Some(&ops_viewer)));
    assert_eq!(ops_sse.status, 200);
    assert_eq!(ops_sse.header("content-type"), Some("text/event-stream"));
    assert_eq!(ops_sse.header("cache-control"), Some("no-store"));
    assert_eq!(ops_sse.header("x-accel-buffering"), Some("no"));
    assert_eq!(ops_sse.header("connection"), Some("close"));

    let mut dual_sse = SseClient::connect(server.map_addr, fx.client_config(Some(&dual_viewer)));
    assert_eq!(dual_sse.status, 200);

    // Initial snapshot + chat frames arrive immediately
    let init_ops = ops_sse.next_named_event("snapshot", Duration::from_secs(2));
    assert_eq!(init_ops.data["tracks"].as_array().unwrap().len(), 0);
    let _ = ops_sse.next_named_event("chat", Duration::from_secs(2));
    let _ = dual_sse.next_named_event("snapshot", Duration::from_secs(2));
    let _ = dual_sse.next_named_event("chat", Duration::from_secs(2));

    // 3. Sub-second track push + strict directional channel isolation
    let now = zulu(0);
    let stale = zulu(300);
    let secret_track = format!(
        r#"<event version="2.0" uid="SEC-1" type="a-h-G" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="35.10" lon="-109.90" hae="0" ce="10" le="10"/><detail><contact callsign="SECRET-UNIT"/></detail></event>"#
    );
    server.publish_cot(fx.client_config(Some(&secret_sender)), &secret_track);

    let dual_secret = dual_sse.wait_for_snapshot(Duration::from_secs(2), |data| {
        data["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["label"] == "SECRET-UNIT")
    });
    assert_eq!(dual_secret["tracks"].as_array().unwrap().len(), 1);

    let ops_track = format!(
        r#"<event version="2.0" uid="OPS-1" type="a-f-G-U-C" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="35.01" lon="-109.98" hae="0" ce="10" le="10"/><detail><contact callsign="OPS-ALPHA"/></detail></event>"#
    );
    let t0 = Instant::now();
    server.publish_cot(fx.client_config(Some(&ops_sender)), &ops_track);
    let ops_snap = ops_sse.wait_for_snapshot(Duration::from_secs(2), |data| {
        data["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["label"] == "OPS-ALPHA")
    });
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "expected sub-second SSE push, elapsed {:?}",
        t0.elapsed()
    );
    // ops_viewer MUST NEVER see SECRET-UNIT
    assert!(
        !ops_snap["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["label"] == "SECRET-UNIT")
    );

    // 4. Shared point creation & withdrawal push
    let expires_at = OffsetDateTime::now_utc().unix_timestamp() + 3600;
    let create_point = server.map_request(
        fx.client_config(Some(&ops_viewer)),
        "POST",
        "/map/api/points",
        Some(
            json!({
                "name": "LZ-NORTH",
                "channel": "ops",
                "latitude": 35.02,
                "longitude": -109.97,
                "color": -65536,
                "expiresAt": expires_at,
            })
            .to_string()
            .as_bytes(),
        ),
        true,
    );
    assert_eq!(create_point.status, 201);
    let point_uid = create_point.json()["uid"].as_str().unwrap().to_owned();
    let _ = ops_sse.wait_for_snapshot(Duration::from_secs(2), |data| {
        data["sharing"]["points"]
            .as_array()
            .is_some_and(|pts| pts.iter().any(|p| p["uid"] == point_uid))
    });

    // 5. Persistent emergency activation & cancellation push
    let em_on = format!(
        r#"<event version="2.0" uid="EM-OPS-1" type="b-a-o-tbl" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="35.015" lon="-109.985" hae="0" ce="10" le="10"/><detail><contact callsign="OPS-ALPHA"/><emergency type="911 Alert">OPS-ALPHA</emergency></detail></event>"#
    );
    server.publish_cot(fx.client_config(Some(&ops_sender)), &em_on);
    let _ = ops_sse.wait_for_snapshot(Duration::from_secs(2), |data| {
        data["emergencies"]
            .as_array()
            .is_some_and(|ems| ems.iter().any(|e| e["uid"] == "EM-OPS-1"))
    });

    let em_off = format!(
        r#"<event version="2.0" uid="EM-OPS-1" type="b-a-o-can" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="35.015" lon="-109.985" hae="0" ce="10" le="10"/><detail><contact callsign="OPS-ALPHA"/><emergency cancel="true"/></detail></event>"#
    );
    server.publish_cot(fx.client_config(Some(&ops_sender)), &em_off);
    let _ = ops_sse.wait_for_snapshot(Duration::from_secs(2), |data| {
        data["emergencies"]
            .as_array()
            .is_some_and(|ems| ems.is_empty())
    });

    // 6. Channel-scoped GeoChat push (including newline injection safety check)
    let chat_resp = server.map_request(
        fx.client_config(Some(&ops_viewer)),
        "POST",
        "/map/api/chat",
        Some(
            json!({
                "channel": "ops",
                "callsign": "TOC-1",
                "message": "Line one\nLine two rally",
            })
            .to_string()
            .as_bytes(),
        ),
        true,
    );
    assert_eq!(chat_resp.status, 201);
    let chat_ev = ops_sse.wait_for_chat(Duration::from_secs(2), |data| {
        data["messages"].as_array().is_some_and(|msgs| {
            msgs.iter()
                .any(|m| m["message"] == "Line one\nLine two rally")
        })
    });
    assert_eq!(chat_ev["messages"][0]["channel"], "ops");

    // 7. Channel shrinkage immediately filters out revoked channel items on dual_viewer
    fx.grant(&dual_viewer.2, "secret", "none");
    let shrunk = dual_sse.wait_for_snapshot(Duration::from_secs(2), |data| {
        let tracks = data["tracks"].as_array().unwrap();
        tracks.iter().any(|t| t["label"] == "OPS-ALPHA")
            && !tracks.iter().any(|t| t["label"] == "SECRET-UNIT")
    });
    assert_eq!(shrunk["channels"], json!(["ops"]));

    // 8. Immediate post-revocation teardown with zero post-revocation events delivered
    fx.disable(&ops_viewer.2);
    // Publish a new track right after disabling ops_viewer; ops_sse MUST NOT receive it!
    let post_revoke = format!(
        r#"<event version="2.0" uid="OPS-POST-REVOKE" type="a-f-G" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="35.03" lon="-109.96" hae="0" ce="10" le="10"/><detail><contact callsign="POST-REVOKE-SECRET"/></detail></event>"#
    );
    server.publish_cot(fx.client_config(Some(&ops_sender)), &post_revoke);

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .expect("revoked SSE stream did not close promptly");
        match ops_sse.next_event(left).unwrap() {
            None => break,
            Some(ev) => {
                let text = ev.data.to_string();
                assert!(
                    !text.contains("POST-REVOKE-SECRET"),
                    "received post-revocation event on disabled stream: {text}"
                );
            }
        }
    }

    // Close dual_sse cleanly so disconnected audit event is emitted
    drop(dual_sse);
    thread::sleep(Duration::from_millis(400));

    let stderr = server.stop_and_stderr();
    assert!(
        stderr.contains("event=sse_stream outcome=connected actor=peer"),
        "missing sse_stream connected audit:\n{stderr}"
    );
    assert!(
        stderr.contains("event=sse_stream outcome=revoked actor=peer"),
        "missing sse_stream revoked audit:\n{stderr}"
    );
    assert!(
        stderr.contains("event=sse_stream outcome=disconnected actor=peer"),
        "missing sse_stream disconnected audit:\n{stderr}"
    );
    assert!(
        stderr.contains("event=sse_stream outcome=unauthenticated actor=peer"),
        "missing sse_stream unauthenticated audit:\n{stderr}"
    );
    assert!(
        stderr.contains("event=sse_stream outcome=forbidden actor=peer"),
        "missing sse_stream forbidden audit:\n{stderr}"
    );
}

#[test]
fn sse_concurrency_cap_returns_503_without_starving_api_and_releases_slots() {
    let fx = Fixture::new();
    let viewer = fx.device("viewer", true);
    fx.grant(&viewer.2, "ops", "receive");
    let server = fx.spawn_server(&["--metrics-bind", "127.0.0.1:0"]);
    let metrics_addr = server.metrics_addr.unwrap();
    let _ = wait_for_metrics_ready(metrics_addr);

    let cfg = fx.client_config(Some(&viewer));
    let mut clients = Vec::with_capacity(rusty_tak::browser_map::MAX_SSE_CLIENTS);
    for _ in 0..rusty_tak::browser_map::MAX_SSE_CLIENTS {
        let mut client = SseClient::connect(server.map_addr, cfg.clone());
        assert_eq!(client.status, 200);
        let _ = client.next_named_event("snapshot", Duration::from_secs(2));
        let _ = client.next_named_event("chat", Duration::from_secs(2));
        clients.push(client);
    }

    // Prometheus metrics report exact active SSE client count (16)
    let m = plain_http(
        metrics_addr,
        "GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert_eq!(m.status, 200);
    let body = String::from_utf8_lossy(&m.body);
    assert_eq!(
        parse_metric_value(&body, "rusty_tak_sse_clients_active"),
        Some(rusty_tak::browser_map::MAX_SSE_CLIENTS as u64),
        "{body}"
    );

    // 17th SSE client fails closed with 503
    let overflow = server.map_request(cfg.clone(), "GET", "/map/api/events", None, false);
    assert_eq!(overflow.status, 503);

    // Normal REST API `/map/api/tracks` is NOT starved while all 16 SSE slots are occupied
    let tracks_resp = server.map_request(cfg.clone(), "GET", "/map/api/tracks", None, false);
    assert_eq!(tracks_resp.status, 200);

    // Closing one SSE client releases its slot promptly so a new SSE stream succeeds
    drop(clients.pop());
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let resp = plain_http(
            metrics_addr,
            "GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        let text = String::from_utf8_lossy(&resp.body);
        if parse_metric_value(&text, "rusty_tak_sse_clients_active")
            == Some((rusty_tak::browser_map::MAX_SSE_CLIENTS - 1) as u64)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "SSE slot did not release after client drop:\n{text}"
        );
        thread::sleep(Duration::from_millis(50));
    }

    let mut replacement = SseClient::connect(server.map_addr, cfg);
    assert_eq!(replacement.status, 200);
    let _ = replacement.next_named_event("snapshot", Duration::from_secs(2));
}

#[test]
fn metrics_bind_enforces_loopback_exposes_accurate_counters_excludes_pii_and_preserves_audit_ring()
{
    let fx = Fixture::new();
    let admin = fx.device("admin", true);
    let udp_sender = fx.device("udp-sender", true);
    fx.set_admin(&admin.2, true);
    fx.grant(&admin.2, "ops", "both");
    fx.grant(&udp_sender.2, "ops", "send");

    // 1. Non-loopback --metrics-bind must be rejected EVEN with --allow-non-loopback-bind
    for bad_addr in ["0.0.0.0:0", "[::]:0", "192.0.2.50:9090"] {
        let output = fx.run_bin(&[
            "--bind",
            "0.0.0.0:0",
            "--allow-non-loopback-bind",
            "--metrics-bind",
            bad_addr,
            "--cert",
            "server.pem",
            "--key",
            "key.pem",
            "--client-ca",
            "ca.pem",
        ]);
        assert!(!output.status.success(), "expected failure for {bad_addr}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("loopback"),
            "expected loopback error for {bad_addr}, got: {stderr}"
        );
    }

    fx.cli(&["point", "init", "--store", "points.sqlite"]);
    let server = fx.spawn_server(&[
        "--metrics-bind",
        "127.0.0.1:0",
        "--point-store",
        "points.sqlite",
        "--history-store",
        "history.sqlite",
        "--emergency-store",
        "emergencies.sqlite",
        "--udp-ingest",
        "127.0.0.1:0",
        "--udp-ingest-identity",
        &udp_sender.2,
    ]);
    let metrics_addr = server.metrics_addr.unwrap();
    let udp_addr = server.udp_addr.unwrap();

    // Wait for readiness on /metrics
    let _ = wait_for_metrics_ready(metrics_addr);

    // 2. Method & path checks (405 on non-GET, 404 on unknown paths)
    let post = plain_http(
        metrics_addr,
        "POST /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert_eq!(post.status, 405);
    assert_eq!(post.header("allow"), Some("GET"));
    let other = plain_http(
        metrics_addr,
        "GET /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert_eq!(other.status, 404);

    // 3. Drive real traffic (UDP accepted + malformed, CoT track, shared point, SSE client)
    let udp_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let now = zulu(0);
    let stale = zulu(300);
    let secret_callsign = "CALLSIGN-PII-CHECK-999";
    let valid_udp = format!(
        r#"<event version="2.0" uid="UDP-METRIC-1" type="a-f-G" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="35.123456" lon="-109.654321" hae="0" ce="10" le="10"/><detail><contact callsign="{secret_callsign}"/></detail></event>"#
    );
    udp_sock.send_to(valid_udp.as_bytes(), udp_addr).unwrap();
    udp_sock.send_to(b"not valid xml", udp_addr).unwrap();

    let mut sse = SseClient::connect(server.map_addr, fx.client_config(Some(&admin)));
    assert_eq!(sse.status, 200);
    let _ = sse.wait_for_snapshot(Duration::from_secs(3), |data| {
        data["tracks"]
            .as_array()
            .is_some_and(|t| t.iter().any(|item| item["label"] == secret_callsign))
    });

    // Wait briefly so malformed UDP datagram is processed too
    let deadline = Instant::now() + Duration::from_secs(3);
    let metrics_resp = loop {
        let resp = plain_http(
            metrics_addr,
            "GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        let text = String::from_utf8_lossy(&resp.body);
        if parse_metric_value(
            &text,
            "rusty_tak_udp_ingest_datagrams_total{outcome=\"accepted\"}",
        ) == Some(1)
            && parse_metric_value(
                &text,
                "rusty_tak_udp_ingest_datagrams_total{outcome=\"malformed\"}",
            ) == Some(1)
        {
            break resp;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for UDP metrics:\n{text}"
        );
        thread::sleep(Duration::from_millis(25));
    };

    assert_eq!(metrics_resp.status, 200);
    assert_eq!(
        metrics_resp.header("content-type"),
        Some("text/plain; version=0.0.4; charset=utf-8")
    );
    assert_eq!(metrics_resp.header("cache-control"), Some("no-store"));

    let text = String::from_utf8(metrics_resp.body).unwrap();
    // Validate Prometheus exposition structure and every required metric family
    for required in [
        "# HELP rusty_tak_ready ",
        "# TYPE rusty_tak_ready gauge",
        "rusty_tak_ready 1",
        "rusty_tak_connections_active ",
        "rusty_tak_sessions_active ",
        "rusty_tak_connection_limit ",
        "rusty_tak_connections_accepted_total ",
        "rusty_tak_connections_closed_total ",
        "rusty_tak_connections_rejected_total{reason=\"capacity\"} ",
        "rusty_tak_connections_rejected_total{reason=\"authentication\"} ",
        "rusty_tak_connections_rejected_total{reason=\"authorization\"} ",
        "rusty_tak_cot_deliveries_total ",
        "rusty_tak_cot_delivered_total ",
        "rusty_tak_cot_dropped_total ",
        "rusty_tak_cot_pending ",
        "rusty_tak_sse_clients_active 1",
        "rusty_tak_udp_ingest_configured 1",
        "rusty_tak_udp_ingest_datagrams_total{outcome=\"accepted\"} 1",
        "rusty_tak_udp_ingest_datagrams_total{outcome=\"denied\"} 0",
        "rusty_tak_udp_ingest_datagrams_total{outcome=\"malformed\"} 1",
        "rusty_tak_federation_configured 0",
        "rusty_tak_federation_connected 0",
        "rusty_tak_store_configured{store=\"devices\"} 1",
        "rusty_tak_store_items{store=\"devices\"} 2",
        "rusty_tak_store_configured{store=\"points\"} 1",
        "rusty_tak_store_configured{store=\"history\"} 1",
        "rusty_tak_store_configured{store=\"emergencies\"} 1",
        "rusty_tak_store_configured{store=\"videos\"} 0",
    ] {
        assert!(text.contains(required), "missing `{required}` in:\n{text}");
    }

    // Strict PII/secret/path exclusion checks
    let dir_str = fx.dir.path().to_string_lossy();
    for forbidden in [
        admin.2.as_str(),
        udp_sender.2.as_str(),
        secret_callsign,
        "35.123456",
        "-109.654321",
        "devices.sqlite",
        "history.sqlite",
        dir_str.as_ref(),
        "BEGIN CERTIFICATE",
        "BEGIN PRIVATE KEY",
    ] {
        assert!(
            !text.contains(forbidden),
            "forbidden sensitive string `{forbidden}` leaked into /metrics:\n{text}"
        );
    }

    // 4. Repeated /metrics scrapes (550 > MAX_RING_ENTRIES=500) must NOT evict the audit ring
    let audit_before = server
        .map_request(
            fx.client_config(Some(&admin)),
            "GET",
            "/map/api/admin/audit?limit=200",
            None,
            false,
        )
        .json();
    let seq_before = audit_before["entries"][0]["seq"].as_u64().unwrap();
    let total_before = audit_before["totalBuffered"].as_u64().unwrap();

    for _ in 0..550 {
        let scrape = plain_http(
            metrics_addr,
            "GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        assert_eq!(scrape.status, 200);
    }

    let audit_after = server
        .map_request(
            fx.client_config(Some(&admin)),
            "GET",
            "/map/api/admin/audit?limit=200",
            None,
            false,
        )
        .json();
    assert_eq!(
        audit_after["entries"][0]["seq"].as_u64().unwrap(),
        seq_before,
        "periodic /metrics scrapes must not append to or evict the in-memory audit ring"
    );
    assert_eq!(audit_after["totalBuffered"].as_u64().unwrap(), total_before);
}

#[cfg(unix)]
#[test]
fn sse_stream_closes_cleanly_with_close_notify_and_audit_on_sigterm() {
    let fx = Fixture::new();
    let viewer = fx.device("viewer", true);
    fx.grant(&viewer.2, "ops", "receive");
    let server = fx.spawn_server(&[]);

    let mut sse = SseClient::connect(server.map_addr, fx.client_config(Some(&viewer)));
    assert_eq!(sse.status, 200);
    let _ = sse.next_named_event("snapshot", Duration::from_secs(2));
    let _ = sse.next_named_event("chat", Duration::from_secs(2));

    let pid = server.child.id().to_string();
    let started = Instant::now();
    let kill_status = Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .expect("send SIGTERM");
    assert!(kill_status.success());

    // Server must immediately wake the active SSE stream, send TLS close_notify,
    // and close cleanly well under the 10s keepalive interval.
    sse.expect_clean_tls_eof(Duration::from_secs(3));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "SSE shutdown took too long: {:?}",
        started.elapsed()
    );

    let (exit, stderr) = server.wait_after_signal();
    assert!(
        exit.success(),
        "expected clean exit on SIGTERM, got {exit}\n{stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "event=sse_stream outcome=connected actor=peer identity={}",
            viewer.2
        )),
        "missing sse_stream connected audit:\n{stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "event=sse_stream outcome=disconnected actor=peer identity={}",
            viewer.2
        )),
        "missing sse_stream disconnected audit on SIGTERM:\n{stderr}"
    );
}
