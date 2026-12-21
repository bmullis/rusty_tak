//! Integration tests for RT-43 (Wave 4 of ADR-0004):
//! - Opt-in `--geofence-store <PATH>` SQLite WAL persistence, startup fail-closed
//!   validation, unconfigured `{ configured: false }` responses, and runtime `503`
//!   fail-closed behavior on store corruption.
//! - Real-time point-in-polygon evaluation across mTLS XML, TAK Protocol v1, and
//!   loopback `--udp-ingest`, with enter/exit/both transitions without alert storms,
//!   affiliation filtering, and `rt-geofence-*` non-looping guard.
//! - Authenticated `/map/api/geofences*` CRUD and breach acknowledgement enforcing
//!   directional channel grants (`receive`/`OUT` vs `send`/`IN` and admin), cross-channel
//!   hijack denial, same-origin CSRF, strict unknown-field rejection, and `Cache-Control: no-store`.
//! - Real-time channel-filtered `event: geofences` SSE push (`GET /map/api/events`),
//!   optional `broadcast_cot` TAK `b-a-g` CoT delivery strictly scoped to the rule's channel,
//!   Admin Health (`GET /map/api/admin/health`) and Prometheus `/metrics` reporting, and
//!   sanitized `audit_v1` classification (`geofence_rule`/`geofence_ack` `actor=peer`,
//!   `geofence_breach` `actor=server`).

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, KeyUsagePurpose,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use rusty_tak::{device, encoding};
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

fn track_xml(uid: &str, callsign: &str, cot_type: &str, lat: f64, lon: f64) -> String {
    let now = zulu(0);
    let stale = zulu(300);
    format!(
        r#"<event version="2.0" uid="{uid}" type="{cot_type}" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="{lat:.6}" lon="{lon:.6}" hae="0" ce="10" le="10"/><detail><contact callsign="{callsign}"/></detail></event>"#
    )
}

fn heartbeat_xml(uid: &str) -> String {
    let now = zulu(0);
    let stale = zulu(60);
    format!(
        r#"<event version="2.0" uid="{uid}" type="t-x-c-t" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="0" lon="0" hae="0" ce="10" le="10"/></event>"#
    )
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
    reader: BufReader<StreamOwned<ClientConnection, TcpStream>>,
}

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

    fn wait_for_geofences(
        &mut self,
        timeout: Duration,
        predicate: impl Fn(&Value) -> bool,
    ) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for matching SSE geofences event");
            match self.next_event(left).unwrap() {
                Some(ev) if ev.event == "geofences" && predicate(&ev.data) => return ev.data,
                Some(_) => continue,
                None => panic!("SSE stream closed before matching geofences event arrived"),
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
            .prefix("rt-43-geofences-")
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
        let expect_metrics = extra_args.contains(&"--metrics-bind");
        let expect_fed = extra_args.contains(&"--federation-bind");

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
        let mut fed_addr = None;
        for _ in 0..10 {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap();
            if n == 0 {
                break;
            }
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Federation transport configured on ") {
                fed_addr = Some(rest.parse::<SocketAddr>().unwrap());
            } else if let Some(rest) = trimmed.strip_prefix("Listening on ") {
                cot_addr = Some(rest.parse::<SocketAddr>().unwrap());
            } else if let Some(rest) = trimmed.strip_prefix("UDP CoT ingest listening on ") {
                udp_addr = Some(rest.parse::<SocketAddr>().unwrap());
            } else if let Some(rest) = trimmed.strip_prefix("Browser map listening on ") {
                map_addr = Some(rest.parse::<SocketAddr>().unwrap());
            } else if let Some(rest) = trimmed.strip_prefix("Metrics listening on ") {
                metrics_addr = Some(rest.parse::<SocketAddr>().unwrap());
            }
            if cot_addr.is_some()
                && map_addr.is_some()
                && (!expect_udp || udp_addr.is_some())
                && (!expect_metrics || metrics_addr.is_some())
                && (!expect_fed || fed_addr.is_some())
            {
                break;
            }
        }
        let Some(cot_addr) = cot_addr else {
            let _ = child.wait();
            let err = stderr_handle.join().unwrap_or_default();
            panic!("rusty-tak failed before CoT listener:\n{err}");
        };
        let Some(map_addr) = map_addr else {
            let _ = child.wait();
            let err = stderr_handle.join().unwrap_or_default();
            panic!("rusty-tak failed before Browser map listener:\n{err}");
        };

        let stdout_drain = thread::spawn(move || {
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                line.clear();
            }
        });

        RunningServer {
            child,
            cot_addr,
            map_addr,
            udp_addr,
            metrics_addr,
            fed_addr,
            stdout_drain: Some(stdout_drain),
            stderr_handle: Some(stderr_handle),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn https_request_raw(
        &self,
        addr: SocketAddr,
        identity: Option<&(Certificate, KeyPair, String)>,
        method: &str,
        target: &str,
        origin: Option<&str>,
        content_type: Option<&str>,
        body: Option<&[u8]>,
    ) -> HttpResponse {
        let config = self.client_config(identity);
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        let conn =
            ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap();
        let mut tls = StreamOwned::new(conn, tcp);

        let host = format!("localhost:{}", addr.port());
        let mut req =
            format!("{method} {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
        if let Some(orig) = origin {
            req.push_str(&format!("Origin: {orig}\r\n"));
        }
        if let Some(ct) = content_type {
            req.push_str(&format!("Content-Type: {ct}\r\n"));
        }
        if let Some(payload) = body {
            req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        tls.write_all(req.as_bytes()).unwrap();
        if let Some(payload) = body {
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
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap();
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
            }
        }
        let body = raw[header_end + 4..].to_vec();
        HttpResponse {
            status,
            headers,
            body,
        }
    }

    fn https_json(
        &self,
        addr: SocketAddr,
        identity: Option<&(Certificate, KeyPair, String)>,
        method: &str,
        target: &str,
        body: Option<Value>,
    ) -> HttpResponse {
        let origin = format!("https://localhost:{}", addr.port());
        let payload = body.map(|v| v.to_string().into_bytes());
        let is_mutating = method != "GET";
        self.https_request_raw(
            addr,
            identity,
            method,
            target,
            is_mutating.then_some(origin.as_str()),
            is_mutating.then_some("application/json"),
            payload.as_deref(),
        )
    }
}

struct RunningServer {
    child: Child,
    cot_addr: SocketAddr,
    map_addr: SocketAddr,
    udp_addr: Option<SocketAddr>,
    metrics_addr: Option<SocketAddr>,
    fed_addr: Option<SocketAddr>,
    stdout_drain: Option<thread::JoinHandle<()>>,
    stderr_handle: Option<thread::JoinHandle<String>>,
}

impl RunningServer {
    fn publish_cot_xml(&self, config: Arc<ClientConfig>, event_xml: &str) {
        let ping = heartbeat_xml("rt43-ping");
        let tcp = TcpStream::connect_timeout(&self.cot_addr, Duration::from_secs(5)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        let conn =
            ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap();
        let mut tls = StreamOwned::new(conn, tcp);
        tls.write_all(event_xml.as_bytes()).unwrap();
        tls.write_all(ping.as_bytes()).unwrap();
        tls.flush().unwrap();

        let mut received = Vec::new();
        let mut buf = [0u8; 4096];
        let ping_bytes = ping.as_bytes();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !received.windows(ping_bytes.len()).any(|w| w == ping_bytes) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for CoT heartbeat echo"
            );
            let n = tls.read(&mut buf).unwrap();
            assert!(n > 0, "CoT session closed before heartbeat echo");
            received.extend_from_slice(&buf[..n]);
        }
    }

    fn scrape_metrics(&self) -> String {
        let addr = self.metrics_addr.expect("metrics listener not started");
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .write_all(b"GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK\r\n"), "{out}");
        out
    }

    fn stop_and_stderr(mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(h) = self.stdout_drain.take() {
            let _ = h.join();
        }
        self.stderr_handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn unconfigured_fallback_and_startup_fail_closed() {
    let fx = Fixture::new();
    let admin = fx.device("admin", true);
    fx.set_admin(&admin.2, true);
    fx.grant(&admin.2, "ops", "both");

    // Startup rejects --geofence-store without --device-store
    let no_dev = fx.run_bin(&[
        "--bind",
        "127.0.0.1:0",
        "--cert",
        "server.pem",
        "--key",
        "key.pem",
        "--client-ca",
        "ca.pem",
        "--geofence-store",
        "geofences.sqlite",
    ]);
    assert!(!no_dev.status.success());
    assert!(
        String::from_utf8_lossy(&no_dev.stderr).contains("--device-store"),
        "{}",
        String::from_utf8_lossy(&no_dev.stderr)
    );

    // Startup fails closed on corrupt geofence store file
    fs::write(fx.dir.path().join("corrupt.sqlite"), b"not a sqlite db").unwrap();
    let corrupt = fx.run_bin(&[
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
        "--geofence-store",
        "corrupt.sqlite",
    ]);
    assert!(!corrupt.status.success());

    // Without --geofence-store: clean { configured: false } across APIs, health, and metrics
    let server = fx.spawn_server(&["--metrics-bind", "127.0.0.1:0"]);
    let tracks = fx.https_json(
        server.map_addr,
        Some(&admin),
        "GET",
        "/map/api/tracks",
        None,
    );
    assert_eq!(tracks.status, 200);
    assert_eq!(tracks.json()["geofenceConfigured"], json!(false));

    let rules = fx.https_json(
        server.map_addr,
        Some(&admin),
        "GET",
        "/map/api/geofences",
        None,
    );
    assert_eq!(rules.status, 200);
    assert_eq!(rules.header("cache-control"), Some("no-store"));
    assert_eq!(rules.json(), json!({ "configured": false, "rules": [] }));

    let breaches = fx.https_json(
        server.map_addr,
        Some(&admin),
        "GET",
        "/map/api/geofences/breaches",
        None,
    );
    assert_eq!(breaches.status, 200);
    assert_eq!(breaches.header("cache-control"), Some("no-store"));
    assert_eq!(
        breaches.json(),
        json!({ "configured": false, "breaches": [] })
    );

    let post_unconf = fx.https_json(
        server.map_addr,
        Some(&admin),
        "POST",
        "/map/api/geofences",
        Some(json!({
            "name": "Box",
            "channel": "ops",
            "triggerMode": "enter",
            "vertices": [[35.0, -110.0], [35.0, -109.9], [35.1, -109.9]]
        })),
    );
    assert_eq!(post_unconf.status, 404);
    assert_eq!(post_unconf.json()["configured"], json!(false));

    let health = fx.https_json(
        server.map_addr,
        Some(&admin),
        "GET",
        "/map/api/admin/health",
        None,
    );
    assert_eq!(health.status, 200);
    assert_eq!(
        health.json()["stores"]["geofences"]["configured"],
        json!(false)
    );

    let metrics = server.scrape_metrics();
    assert!(
        metrics.contains("rusty_tak_store_configured{store=\"geofences\"} 0\n"),
        "{metrics}"
    );
    assert!(
        metrics.contains("rusty_tak_store_items{store=\"geofences\"} 0\n"),
        "{metrics}"
    );

    let _ = server.stop_and_stderr();
}

#[test]
fn geofences_end_to_end_evaluation_isolation_sse_broadcast_and_fail_closed() {
    let fx = Fixture::new();
    let admin = fx.device("admin", true);
    let ops_peer = fx.device("ops-peer", true);
    let ops_ro = fx.device("ops-ro", true);
    let secret_peer = fx.device("secret-peer", true);
    let udp_sensor = fx.device("udp-sensor", true);
    let unregistered = fx.device("unregistered", false);

    fx.set_admin(&admin.2, true);
    fx.grant(&admin.2, "ops", "both");
    fx.grant(&admin.2, "secret", "both");
    fx.grant(&ops_peer.2, "ops", "both");
    fx.grant(&ops_ro.2, "ops", "receive");
    fx.grant(&secret_peer.2, "secret", "both");
    fx.grant(&udp_sensor.2, "ops", "send");

    let server = fx.spawn_server(&[
        "--geofence-store",
        "geofences.sqlite",
        "--udp-ingest",
        "127.0.0.1:0",
        "--udp-ingest-identity",
        &udp_sensor.2,
        "--metrics-bind",
        "127.0.0.1:0",
    ]);

    // 1. Auth & CSRF & unknown-field rejection checks
    assert_eq!(
        fx.https_json(server.map_addr, None, "GET", "/map/api/geofences", None)
            .status,
        401
    );
    assert_eq!(
        fx.https_json(
            server.map_addr,
            Some(&unregistered),
            "GET",
            "/map/api/geofences",
            None
        )
        .status,
        403
    );

    let square = json!([
        [35.00, -110.00],
        [35.00, -109.96],
        [35.04, -109.96],
        [35.04, -110.00]
    ]);
    let bad_csrf = fx.https_request_raw(
        server.map_addr,
        Some(&ops_peer),
        "POST",
        "/map/api/geofences",
        Some("https://evil.example"),
        Some("application/json"),
        Some(
            json!({
                "name": "Bad Origin",
                "channel": "ops",
                "triggerMode": "enter",
                "vertices": square
            })
            .to_string()
            .as_bytes(),
        ),
    );
    assert_eq!(bad_csrf.status, 403);

    let unknown_field = fx.https_json(
        server.map_addr,
        Some(&ops_peer),
        "POST",
        "/map/api/geofences",
        Some(json!({
            "name": "Extra Field",
            "channel": "ops",
            "triggerMode": "enter",
            "vertices": square,
            "unexpected": true
        })),
    );
    assert_eq!(unknown_field.status, 400);

    // Receive-only peer cannot create rules (403)
    let ro_create = fx.https_json(
        server.map_addr,
        Some(&ops_ro),
        "POST",
        "/map/api/geofences",
        Some(json!({
            "name": "RO Attempt",
            "channel": "ops",
            "triggerMode": "enter",
            "vertices": square
        })),
    );
    assert_eq!(ro_create.status, 403);

    // ops-peer cannot create on secret (403)
    let cross_create = fx.https_json(
        server.map_addr,
        Some(&ops_peer),
        "POST",
        "/map/api/geofences",
        Some(json!({
            "name": "Cross Channel",
            "channel": "secret",
            "triggerMode": "enter",
            "vertices": square
        })),
    );
    assert_eq!(cross_create.status, 403);

    // 2. Create rules:
    //    - Rule A on ops: trigger=both, affiliation=hostile, broadcastCot=true
    //    - Rule B on secret: trigger=enter, affiliation=all, broadcastCot=false
    let rule_a_resp = fx.https_json(
        server.map_addr,
        Some(&ops_peer),
        "POST",
        "/map/api/geofences",
        Some(json!({
            "name": "North <Gate> & \"HQ\"",
            "channel": "ops",
            "triggerMode": "both",
            "affiliation": "hostile",
            "vertices": square,
            "broadcastCot": true
        })),
    );
    assert_eq!(
        rule_a_resp.status,
        201,
        "{}",
        String::from_utf8_lossy(&rule_a_resp.body)
    );
    let rule_a_id = rule_a_resp.json()["id"].as_i64().unwrap();

    let rule_b_resp = fx.https_json(
        server.map_addr,
        Some(&secret_peer),
        "POST",
        "/map/api/geofences",
        Some(json!({
            "name": "Secret Vault",
            "channel": "secret",
            "triggerMode": "enter",
            "affiliation": "all",
            "vertices": square,
            "broadcastCot": false
        })),
    );
    assert_eq!(rule_b_resp.status, 201);
    let rule_b_id = rule_b_resp.json()["id"].as_i64().unwrap();

    // Cross-channel hijack denial: ops-peer cannot toggle, update, move into secret, or delete secret rule
    assert_eq!(
        fx.https_json(
            server.map_addr,
            Some(&ops_peer),
            "POST",
            &format!("/map/api/geofences/{rule_b_id}/toggle"),
            Some(json!({ "enabled": false })),
        )
        .status,
        403
    );
    assert_eq!(
        fx.https_json(
            server.map_addr,
            Some(&ops_peer),
            "PATCH",
            &format!("/map/api/geofences/{rule_a_id}"),
            Some(json!({ "channel": "secret" })),
        )
        .status,
        403
    );
    assert_eq!(
        fx.https_json(
            server.map_addr,
            Some(&ops_peer),
            "DELETE",
            &format!("/map/api/geofences/{rule_b_id}"),
            Some(json!({})),
        )
        .status,
        403
    );

    // Directional isolation on GET /map/api/geofences
    let ops_rules = fx
        .https_json(
            server.map_addr,
            Some(&ops_ro),
            "GET",
            "/map/api/geofences",
            None,
        )
        .json();
    assert_eq!(ops_rules["rules"].as_array().unwrap().len(), 1);
    assert_eq!(ops_rules["rules"][0]["id"], json!(rule_a_id));
    assert_eq!(ops_rules["rules"][0]["canManage"], json!(false));

    let secret_rules = fx
        .https_json(
            server.map_addr,
            Some(&secret_peer),
            "GET",
            "/map/api/geofences",
            None,
        )
        .json();
    assert_eq!(secret_rules["rules"].as_array().unwrap().len(), 1);
    assert_eq!(secret_rules["rules"][0]["id"], json!(rule_b_id));

    // 3. Connect SSE listeners (ops_ro and secret_peer) + mTLS CoT listeners (ops_ro and secret_peer)
    let mut ops_sse = SseClient::connect(server.map_addr, fx.client_config(Some(&ops_ro)));
    assert_eq!(ops_sse.status, 200);
    let init_ops_geo =
        ops_sse.wait_for_geofences(Duration::from_secs(3), |d| d["configured"] == json!(true));
    assert_eq!(init_ops_geo["rules"].as_array().unwrap().len(), 1);

    let mut secret_sse = SseClient::connect(server.map_addr, fx.client_config(Some(&secret_peer)));
    assert_eq!(secret_sse.status, 200);
    let _ =
        secret_sse.wait_for_geofences(Duration::from_secs(3), |d| d["configured"] == json!(true));

    // Open two persistent mTLS CoT receivers to verify broadcast_cot channel isolation
    let open_cot_receiver = |identity: &(Certificate, KeyPair, String)| {
        let tcp = TcpStream::connect_timeout(&server.cot_addr, Duration::from_secs(3)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_millis(600)))
            .unwrap();
        let conn = ClientConnection::new(
            fx.client_config(Some(identity)),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap();
        let mut tls = StreamOwned::new(conn, tcp);
        // Send heartbeat so session is fully admitted and registered in relay members
        let ping = heartbeat_xml("rx-ready");
        tls.write_all(ping.as_bytes()).unwrap();
        tls.flush().unwrap();
        let mut buf = [0u8; 2048];
        let _ = tls.read(&mut buf).unwrap();
        tls
    };
    let mut ops_cot_rx = open_cot_receiver(&ops_ro);
    let mut secret_cot_rx = open_cot_receiver(&secret_peer);

    // 4. Affiliation filter: friendly track inside ops polygon MUST NOT trigger hostile-only Rule A
    server.publish_cot_xml(
        fx.client_config(Some(&ops_peer)),
        &track_xml("FRIEND-1", "FRIENDLY-INSIDE", "a-f-G-U-C", 35.02, -109.98),
    );
    // Synthetic rt-geofence-* UID spoof MUST NEVER trigger even with hostile type inside polygon
    server.publish_cot_xml(
        fx.client_config(Some(&ops_peer)),
        &track_xml(
            "rt-geofence-spoof-1",
            "SPOOF-LOOP",
            "a-h-G-U-C",
            35.02,
            -109.98,
        ),
    );
    let after_ignored = fx
        .https_json(
            server.map_addr,
            Some(&ops_ro),
            "GET",
            "/map/api/geofences/breaches",
            None,
        )
        .json();
    assert_eq!(after_ignored["breaches"].as_array().unwrap().len(), 0);

    // 5. Crossing transitions without alert storms:
    //    Outside -> Inside -> Inside -> Outside -> Outside
    let ops_cfg = fx.client_config(Some(&ops_peer));
    server.publish_cot_xml(
        ops_cfg.clone(),
        &track_xml("BANDIT-1", "BANDIT &lt;1&gt;", "a-h-G-U-C", 34.95, -109.98),
    );
    server.publish_cot_xml(
        ops_cfg.clone(),
        &track_xml("BANDIT-1", "BANDIT &lt;1&gt;", "a-h-G-U-C", 35.02, -109.98),
    );
    server.publish_cot_xml(
        ops_cfg.clone(),
        &track_xml(
            "BANDIT-1",
            "BANDIT &lt;1&gt;",
            "a-h-G-U-C",
            35.025,
            -109.975,
        ),
    );

    // Verify SSE receives exactly 1 enter breach on ops_sse
    let enter_sse = ops_sse.wait_for_geofences(Duration::from_secs(3), |d| {
        d["breaches"].as_array().is_some_and(|arr| !arr.is_empty())
    });
    let enter_breaches = enter_sse["breaches"].as_array().unwrap();
    assert_eq!(enter_breaches.len(), 1);
    assert_eq!(enter_breaches[0]["transition"], json!("enter"));
    assert_eq!(enter_breaches[0]["callsign"], json!("BANDIT <1>"));
    assert_eq!(enter_breaches[0]["affiliation"], json!("hostile"));
    let enter_breach_id = enter_breaches[0]["id"].as_i64().unwrap();

    // Verify ops_cot_rx received the XML-escaped TAK b-a-g alert for Rule A
    let mut ops_received = String::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !ops_received.contains("type=\"b-a-g\"") {
        let mut buf = [0u8; 4096];
        match ops_cot_rx.read(&mut buf) {
            Ok(n) if n > 0 => ops_received.push_str(&String::from_utf8_lossy(&buf[..n])),
            _ => {}
        }
    }
    let expected_uid = format!("uid=\"rt-geofence-{rule_a_id}-{enter_breach_id}\"");
    assert!(
        ops_received.contains("type=\"b-a-g\"") && ops_received.contains(&expected_uid),
        "ops receiver missing geofence b-a-g alert:\n{ops_received}"
    );
    assert!(
        ops_received.contains("GEOFENCE: North &lt;Gate&gt; &amp; &quot;HQ&quot;"),
        "missing XML-escaped callsign:\n{ops_received}"
    );

    // Verify secret_cot_rx NEVER received ops's geofence alert!
    let mut secret_buf = [0u8; 4096];
    if let Ok(n) = secret_cot_rx.read(&mut secret_buf) {
        let secret_text = String::from_utf8_lossy(&secret_buf[..n]);
        assert!(
            !secret_text.contains("rt-geofence-") && !secret_text.contains("BANDIT"),
            "secret receiver leaked ops alert: {secret_text}"
        );
    }

    // Move BANDIT-1 outside twice -> should record exactly 1 exit breach (total 2)
    server.publish_cot_xml(
        ops_cfg.clone(),
        &track_xml("BANDIT-1", "BANDIT &lt;1&gt;", "a-h-G-U-C", 35.09, -109.98),
    );
    server.publish_cot_xml(
        ops_cfg,
        &track_xml("BANDIT-1", "BANDIT &lt;1&gt;", "a-h-G-U-C", 35.10, -109.98),
    );

    let exit_sse = ops_sse.wait_for_geofences(Duration::from_secs(3), |d| {
        d["breaches"].as_array().is_some_and(|arr| arr.len() == 2)
    });
    assert_eq!(exit_sse["breaches"][0]["transition"], json!("exit"));

    // 6. Loopback UDP ingest triggers geofence breach on ops
    let udp_addr = server.udp_addr.expect("udp ingest enabled");
    let udp_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let udp_track = track_xml("UDP-HOSTILE", "UDP-RADAR-1", "a-h-A-M-F", 35.015, -109.985);
    udp_sock.send_to(udp_track.as_bytes(), udp_addr).unwrap();

    let udp_sse = ops_sse.wait_for_geofences(Duration::from_secs(3), |d| {
        d["breaches"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|b| b["uid"] == json!("UDP-HOSTILE")))
    });
    assert_eq!(udp_sse["breaches"].as_array().unwrap().len(), 3);

    // secret-peer MUST STILL see 0 breaches!
    let secret_breaches = fx
        .https_json(
            server.map_addr,
            Some(&secret_peer),
            "GET",
            "/map/api/geofences/breaches",
            None,
        )
        .json();
    assert_eq!(secret_breaches["breaches"].as_array().unwrap().len(), 0);

    // 7. Breach acknowledgement authorization + unknown-field rejection + SSE update
    assert_eq!(
        fx.https_json(
            server.map_addr,
            Some(&ops_ro),
            "POST",
            &format!("/map/api/geofences/breaches/{enter_breach_id}/acknowledge"),
            Some(json!({})),
        )
        .status,
        403
    );
    assert_eq!(
        fx.https_json(
            server.map_addr,
            Some(&ops_peer),
            "POST",
            &format!("/map/api/geofences/breaches/{enter_breach_id}/acknowledge"),
            Some(json!({ "extra": 1 })),
        )
        .status,
        400
    );
    let ack_resp = fx.https_json(
        server.map_addr,
        Some(&ops_peer),
        "POST",
        &format!("/map/api/geofences/breaches/{enter_breach_id}/acknowledge"),
        Some(json!({})),
    );
    assert_eq!(ack_resp.status, 200);
    assert!(ack_resp.json()["acknowledgedAt"].is_number());
    assert_eq!(ack_resp.json()["acknowledgedBy"], json!(ops_peer.2));

    let ack_sse = ops_sse.wait_for_geofences(Duration::from_secs(3), |d| {
        d["breaches"].as_array().is_some_and(|arr| {
            arr.iter()
                .any(|b| b["id"] == json!(enter_breach_id) && b["acknowledgedAt"].is_number())
        })
    });
    assert!(ack_sse["breaches"].is_array());

    // 8. Admin Health & Prometheus /metrics
    let health = fx
        .https_json(
            server.map_addr,
            Some(&admin),
            "GET",
            "/map/api/admin/health",
            None,
        )
        .json();
    let geo_health = &health["stores"]["geofences"];
    assert_eq!(geo_health["configured"], json!(true));
    assert!(geo_health["sizeBytes"].as_u64().unwrap() > 0);
    assert_eq!(geo_health["itemCount"], json!(2));
    assert_eq!(geo_health["activeCount"], json!(3));

    let metrics = server.scrape_metrics();
    assert!(
        metrics.contains("rusty_tak_store_configured{store=\"geofences\"} 1\n"),
        "{metrics}"
    );
    assert!(
        metrics.contains("rusty_tak_store_items{store=\"geofences\"} 2\n"),
        "{metrics}"
    );
    assert!(
        !metrics.contains("BANDIT"),
        "metrics must never leak callsigns"
    );
    assert!(
        !metrics.contains("geofences.sqlite"),
        "metrics must never leak paths"
    );

    // 9. Fail-closed 503 on runtime store corruption
    fs::write(fx.dir.path().join("geofences.sqlite"), b"corrupted-bytes").unwrap();
    assert_eq!(
        fx.https_json(
            server.map_addr,
            Some(&ops_peer),
            "GET",
            "/map/api/geofences",
            None
        )
        .status,
        503
    );
    assert_eq!(
        fx.https_json(
            server.map_addr,
            Some(&ops_peer),
            "GET",
            "/map/api/geofences/breaches",
            None
        )
        .status,
        503
    );
    assert_eq!(
        fx.https_json(
            server.map_addr,
            Some(&admin),
            "GET",
            "/map/api/admin/health",
            None
        )
        .status,
        503
    );

    drop(ops_sse);
    drop(secret_sse);
    let stderr = server.stop_and_stderr();
    assert!(
        stderr.contains("event=geofence_rule outcome=created actor=peer"),
        "missing geofence_rule created audit:\n{stderr}"
    );
    assert!(
        stderr.contains("event=geofence_rule outcome=csrf_rejected actor=peer"),
        "missing geofence_rule csrf_rejected audit:\n{stderr}"
    );
    assert!(
        stderr.contains("event=geofence_rule outcome=forbidden actor=peer"),
        "missing geofence_rule forbidden audit:\n{stderr}"
    );
    assert!(
        stderr.contains("event=geofence_breach outcome=enter actor=server"),
        "missing geofence_breach enter audit:\n{stderr}"
    );
    assert!(
        stderr.contains("event=geofence_breach outcome=exit actor=server"),
        "missing geofence_breach exit audit:\n{stderr}"
    );
    assert!(
        stderr.contains("event=geofence_ack outcome=acknowledged actor=peer"),
        "missing geofence_ack acknowledged audit:\n{stderr}"
    );
    assert!(
        !stderr.contains("BANDIT <1>") && !stderr.contains("North <Gate>"),
        "audit log must never leak callsigns or rule names:\n{stderr}"
    );
}

#[test]
fn geofences_evaluate_tak_protocol_v1_tracks() {
    let fx = Fixture::new();
    let ops_peer = fx.device("ops-v1", true);
    fx.grant(&ops_peer.2, "ops", "both");

    let server = fx.spawn_server(&[
        "--encoding",
        "tak-v1",
        "--geofence-store",
        "geofences-v1.sqlite",
    ]);

    let create = fx.https_json(
        server.map_addr,
        Some(&ops_peer),
        "POST",
        "/map/api/geofences",
        Some(json!({
            "name": "V1 Box",
            "channel": "ops",
            "triggerMode": "enter",
            "affiliation": "friendly",
            "vertices": [
                [35.00, -110.00],
                [35.00, -109.96],
                [35.04, -109.96],
                [35.04, -110.00]
            ]
        })),
    );
    assert_eq!(create.status, 201);

    // Connect over mTLS, negotiate TAK Protocol v1 protobuf, send protobuf track inside polygon
    let tcp = TcpStream::connect_timeout(&server.cot_addr, Duration::from_secs(5)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
    let conn = ClientConnection::new(
        fx.client_config(Some(&ops_peer)),
        ServerName::try_from("localhost").unwrap(),
    )
    .unwrap();
    let mut tls = StreamOwned::new(conn, tcp);

    // Read server's TAK v1 support advertisement XML
    let mut buf = [0u8; 4096];
    let n = tls.read(&mut buf).unwrap();
    assert!(
        String::from_utf8_lossy(&buf[..n]).contains("TakControl"),
        "expected TakControl offer"
    );
    // Request TAK Protocol v1
    let now = zulu(0);
    let stale = zulu(120);
    let req = format!(
        r#"<event version="2.0" uid="v1-req" type="t-x-takp-q" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="0" lon="0" hae="0" ce="0" le="0"/><detail><TakControl><TakRequest version="1"/></TakControl></detail></event>"#
    );
    tls.write_all(req.as_bytes()).unwrap();
    tls.flush().unwrap();
    let n = tls.read(&mut buf).unwrap();
    assert!(
        String::from_utf8_lossy(&buf[..n]).contains("status=\"true\""),
        "expected TakResponse status=true"
    );

    // Send TAK v1 protobuf track inside polygon + protobuf heartbeat barrier
    let v1_track = track_xml("V1-TRACK-1", "PROTO-ALPHA", "a-f-G-U-C", 35.02, -109.98);
    let v1_proto = encoding::to_protobuf(v1_track.as_bytes(), rusty_tak::MAX_EVENT_BYTES).unwrap();
    let v1_ping = heartbeat_xml("v1-ping");
    let v1_ping_proto =
        encoding::to_protobuf(v1_ping.as_bytes(), rusty_tak::MAX_EVENT_BYTES).unwrap();
    tls.write_all(&v1_proto).unwrap();
    tls.write_all(&v1_ping_proto).unwrap();
    tls.flush().unwrap();
    let n = tls.read(&mut buf).unwrap();
    assert!(n > 0, "expected protobuf heartbeat echo");

    let breaches = fx
        .https_json(
            server.map_addr,
            Some(&ops_peer),
            "GET",
            "/map/api/geofences/breaches",
            None,
        )
        .json();
    let list = breaches["breaches"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{breaches}");
    assert_eq!(list[0]["uid"], json!("V1-TRACK-1"));
    assert_eq!(list[0]["callsign"], json!("PROTO-ALPHA"));
    assert_eq!(list[0]["transition"], json!("enter"));

    let _ = server.stop_and_stderr();
}

#[test]
fn geofences_scope_federated_peer_to_pinned_federation_channel() {
    let fx = Fixture::new();
    let admin = fx.device("admin-fed", true);
    let ops_rx_dev = fx.device("ops-rx", true);
    let secret_rx_dev = fx.device("secret-rx", true);
    let fed_peer = fx.device("fed-peer", true);

    fx.set_admin(&admin.2, true);
    fx.grant(&admin.2, "ops", "both");
    fx.grant(&admin.2, "secret", "both");
    fx.grant(&ops_rx_dev.2, "ops", "receive");
    fx.grant(&secret_rx_dev.2, "secret", "receive");
    // Deliberately grant fed_peer send+receive on BOTH ops and secret; the
    // pinned --federation-channel ops MUST prevent it from triggering secret
    // geofence rules or b-a-g broadcasts!
    fx.grant(&fed_peer.2, "ops", "both");
    fx.grant(&fed_peer.2, "secret", "both");

    let server = fx.spawn_server(&[
        "--geofence-store",
        "geofences-fed.sqlite",
        "--federation-bind",
        "127.0.0.1:0",
        "--federation-cert",
        "server.pem",
        "--federation-key",
        "key.pem",
        "--federation-ca",
        "ca.pem",
        "--federation-peer",
        &fed_peer.2,
        "--federation-channel",
        "ops",
        "--federation-hostname",
        "localhost",
    ]);
    let fed_addr = server.fed_addr.expect("federation listener bound");

    let square = json!([
        [35.00, -110.00],
        [35.00, -109.96],
        [35.04, -109.96],
        [35.04, -110.00]
    ]);
    let ops_rule = fx.https_json(
        server.map_addr,
        Some(&admin),
        "POST",
        "/map/api/geofences",
        Some(json!({
            "name": "Ops Fed Zone",
            "channel": "ops",
            "triggerMode": "enter",
            "affiliation": "hostile",
            "vertices": square,
            "broadcastCot": true
        })),
    );
    assert_eq!(ops_rule.status, 201);
    let ops_rule_id = ops_rule.json()["id"].as_i64().unwrap();

    let secret_rule = fx.https_json(
        server.map_addr,
        Some(&admin),
        "POST",
        "/map/api/geofences",
        Some(json!({
            "name": "Secret Fed Zone",
            "channel": "secret",
            "triggerMode": "enter",
            "affiliation": "hostile",
            "vertices": square,
            "broadcastCot": true
        })),
    );
    assert_eq!(secret_rule.status, 201);

    let open_cot_receiver = |identity: &(Certificate, KeyPair, String)| {
        let tcp = TcpStream::connect_timeout(&server.cot_addr, Duration::from_secs(3)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_millis(600)))
            .unwrap();
        let conn = ClientConnection::new(
            fx.client_config(Some(identity)),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap();
        let mut tls = StreamOwned::new(conn, tcp);
        let ping = heartbeat_xml("fed-rx-ready");
        tls.write_all(ping.as_bytes()).unwrap();
        tls.flush().unwrap();
        let mut buf = [0u8; 2048];
        let _ = tls.read(&mut buf).unwrap();
        tls
    };
    let mut ops_rx = open_cot_receiver(&ops_rx_dev);
    let mut secret_rx = open_cot_receiver(&secret_rx_dev);

    // Connect federated peer on --federation-bind and send a hostile track inside the shared polygon
    let fed_tcp = TcpStream::connect_timeout(&fed_addr, Duration::from_secs(3)).unwrap();
    fed_tcp
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let fed_conn = ClientConnection::new(
        fx.client_config(Some(&fed_peer)),
        ServerName::try_from("localhost").unwrap(),
    )
    .unwrap();
    let mut fed_tls = StreamOwned::new(fed_conn, fed_tcp);
    let fed_track = track_xml("FED-HOSTILE-1", "FED-BANDIT", "a-h-G-U-C", 35.02, -109.98);
    fed_tls.write_all(fed_track.as_bytes()).unwrap();
    fed_tls.flush().unwrap();

    // ops_rx MUST receive the b-a-g geofence alert for Ops Fed Zone (pinned federation channel)
    let mut ops_received = String::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !ops_received.contains("type=\"b-a-g\"") {
        let mut buf = [0u8; 4096];
        match ops_rx.read(&mut buf) {
            Ok(n) if n > 0 => ops_received.push_str(&String::from_utf8_lossy(&buf[..n])),
            _ => {}
        }
    }
    assert!(
        ops_received.contains("type=\"b-a-g\"")
            && ops_received.contains(&format!("uid=\"rt-geofence-{ops_rule_id}-")),
        "ops receiver missing federated geofence b-a-g alert:\n{ops_received}"
    );

    // secret_rx MUST receive ZERO geofence alerts or relayed tracks from fed_peer
    let mut secret_buf = [0u8; 4096];
    if let Ok(n) = secret_rx.read(&mut secret_buf) {
        let text = String::from_utf8_lossy(&secret_buf[..n]);
        assert!(
            !text.contains("rt-geofence-") && !text.contains("FED-HOSTILE-1"),
            "secret receiver leaked federated event or geofence alert: {text}"
        );
    }

    // Admin inspects all breaches across ops and secret: ONLY ops must have a breach!
    let all_breaches = fx
        .https_json(
            server.map_addr,
            Some(&admin),
            "GET",
            "/map/api/geofences/breaches",
            None,
        )
        .json();
    let list = all_breaches["breaches"].as_array().unwrap();
    assert_eq!(
        list.len(),
        1,
        "expected only 1 ops breach, got: {all_breaches}"
    );
    assert_eq!(list[0]["channel"], json!("ops"));
    assert_eq!(list[0]["ruleName"], json!("Ops Fed Zone"));
    assert_eq!(list[0]["uid"], json!("FED-HOSTILE-1"));

    drop(fed_tls);
    let _ = server.stop_and_stderr();
}
