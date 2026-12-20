//! Integration tests for RT-39 (Wave 4):
//! - Authenticated `GET /map/api/videos` channel isolation, inactive filtering, live revocation,
//!   unconfigured `{ configured: false, feeds: [] }`, and corrupt/deleted store `503` fail-closed.
//! - `/map/api/tracks` `videoConfigured` flag and workspace CSP `media-src 'self'`.
//! - Admin `GET /map/api/admin/health` non-admin `403`, unauthenticated `401`, UDP ingest
//!   accepted/denied/malformed counters, live federation peer link telemetry, store disk size &
//!   retention reporting without leaking host paths, and stderr-only poll auditing that never
//!   evicts the 500-entry in-memory audit ring buffer.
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

struct Fixture {
    dir: tempfile::TempDir,
    root: Certificate,
    issuer: Issuer<'static, KeyPair>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("rt-39-video-health-")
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
        for ch in ["ops", "recon", "secret"] {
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
        let mut fed_addr = None;
        for _ in 0..8 {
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
            }
            if cot_addr.is_some()
                && map_addr.is_some()
                && (!expect_udp || udp_addr.is_some())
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
            fed_addr,
            stdout_drain: Some(stdout_drain),
            stderr_handle: Some(stderr_handle),
        }
    }

    fn https_request(
        &self,
        addr: SocketAddr,
        identity: Option<&(Certificate, KeyPair, String)>,
        method: &str,
        target: &str,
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
        if let Some(payload) = body {
            req.push_str(&format!(
                "Origin: https://{host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
                payload.len()
            ));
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
}

struct RunningServer {
    child: Child,
    #[allow(dead_code)]
    cot_addr: SocketAddr,
    map_addr: SocketAddr,
    udp_addr: Option<SocketAddr>,
    fed_addr: Option<SocketAddr>,
    stdout_drain: Option<thread::JoinHandle<()>>,
    stderr_handle: Option<thread::JoinHandle<String>>,
}

impl RunningServer {
    fn stop_and_capture_stderr(mut self) -> String {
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
        if let Some(h) = self.stdout_drain.take() {
            let _ = h.join();
        }
        if let Some(h) = self.stderr_handle.take() {
            let _ = h.join();
        }
    }
}

#[test]
fn map_videos_unconfigured_auth_and_csp_boundaries() {
    let fixture = Fixture::new();
    let viewer = fixture.device("viewer", true);
    let unregistered = fixture.device("unregistered", false);
    fixture.grant(&viewer.2, "ops", "receive");

    let server = fixture.spawn_server(&[]);

    // Unauthenticated -> 401
    let unauth = fixture.https_request(server.map_addr, None, "GET", "/map/api/videos", None);
    assert_eq!(unauth.status, 401);

    // Unregistered -> 403
    let unreg = fixture.https_request(
        server.map_addr,
        Some(&unregistered),
        "GET",
        "/map/api/videos",
        None,
    );
    assert_eq!(unreg.status, 403);

    // Method not allowed -> 405
    let post = fixture.https_request(
        server.map_addr,
        Some(&viewer),
        "POST",
        "/map/api/videos",
        Some(b"{}"),
    );
    assert_eq!(post.status, 405);

    // Configured: false when --video-store omitted, Cache-Control: no-store, strict CSP
    let resp = fixture.https_request(
        server.map_addr,
        Some(&viewer),
        "GET",
        "/map/api/videos",
        None,
    );
    assert_eq!(resp.status, 200);
    assert_eq!(resp.header("cache-control"), Some("no-store"));
    let csp = resp.header("content-security-policy").expect("CSP header");
    assert!(
        csp.contains("media-src 'self'"),
        "CSP should allow same-origin media only: {csp}"
    );
    assert!(
        !csp.contains("media-src *"),
        "CSP must never use wildcard media-src: {csp}"
    );
    assert!(
        !csp.contains("script-src 'self' 'unsafe-inline'"),
        "CSP must not relax script-src: {csp}"
    );
    assert_eq!(resp.json(), json!({ "configured": false, "feeds": [] }));

    // /map/api/tracks exposes videoConfigured: false
    let tracks = fixture.https_request(
        server.map_addr,
        Some(&viewer),
        "GET",
        "/map/api/tracks",
        None,
    );
    assert_eq!(tracks.status, 200);
    assert_eq!(tracks.json()["videoConfigured"], json!(false));
}

#[test]
fn map_videos_channel_isolation_live_revocation_and_corrupt_503() {
    let fixture = Fixture::new();
    let admin = fixture.device("admin", true);
    let viewer = fixture.device("viewer", true);
    let send_only = fixture.device("send-only", true);
    fixture.set_admin(&admin.2, true);
    fixture.grant(&viewer.2, "ops", "receive");
    fixture.grant(&send_only.2, "ops", "send");

    fixture.cli(&["video", "init", "--store", "videos.sqlite"]);
    fixture.cli(&[
        "video",
        "add",
        "--store",
        "videos.sqlite",
        "--uid",
        "cam-ops-live",
        "--alias",
        "Ops Gate RTSP",
        "--url",
        "rtsp://10.10.0.10:8554/live/ops",
        "--channel",
        "ops",
    ]);
    fixture.cli(&[
        "video",
        "add",
        "--store",
        "videos.sqlite",
        "--uid",
        "cam-recon-live",
        "--alias",
        "Recon SRT",
        "--url",
        "srt://10.10.0.11:9000/recon",
        "--channel",
        "recon",
    ]);
    fixture.cli(&[
        "video",
        "add",
        "--store",
        "videos.sqlite",
        "--uid",
        "cam-secret-live",
        "--alias",
        "Secret HLS",
        "--url",
        "https://10.10.0.12/secret.m3u8",
        "--channel",
        "secret",
    ]);

    let server = fixture.spawn_server(&["--video-store", "videos.sqlite"]);

    // Add an inactive feed on ops via admin API
    let inactive_payload = serde_json::to_vec(&json!({
        "uid": "cam-ops-off",
        "alias": "Ops Offline Cam",
        "url": "rtsp://10.10.0.13:8554/off",
        "channel": "ops",
        "active": false
    }))
    .unwrap();
    let created = fixture.https_request(
        server.map_addr,
        Some(&admin),
        "POST",
        "/map/api/admin/videos",
        Some(&inactive_payload),
    );
    assert_eq!(created.status, 201);

    // /map/api/tracks exposes videoConfigured: true
    let tracks = fixture.https_request(
        server.map_addr,
        Some(&viewer),
        "GET",
        "/map/api/tracks",
        None,
    );
    assert_eq!(tracks.status, 200);
    assert_eq!(tracks.json()["videoConfigured"], json!(true));

    // Viewer with ops:receive sees ONLY active ops feed
    let v_resp = fixture.https_request(
        server.map_addr,
        Some(&viewer),
        "GET",
        "/map/api/videos",
        None,
    );
    assert_eq!(v_resp.status, 200);
    assert_eq!(v_resp.header("cache-control"), Some("no-store"));
    let v_json = v_resp.json();
    assert_eq!(v_json["configured"], json!(true));
    let feeds = v_json["feeds"].as_array().unwrap();
    assert_eq!(feeds.len(), 1);
    assert_eq!(feeds[0]["uid"], "cam-ops-live");
    assert_eq!(feeds[0]["alias"], "Ops Gate RTSP");
    assert_eq!(feeds[0]["protocol"], "rtsp");
    assert_eq!(feeds[0]["channel"], "ops");
    assert_eq!(feeds[0]["url"], "rtsp://10.10.0.10:8554/live/ops");
    assert!(feeds[0]["updatedAt"].as_str().unwrap().ends_with('Z'));

    // Send-only device on ops receives zero feeds (strict OUT grant enforcement)
    let so_resp = fixture.https_request(
        server.map_addr,
        Some(&send_only),
        "GET",
        "/map/api/videos",
        None,
    );
    assert_eq!(so_resp.status, 200);
    assert_eq!(so_resp.json(), json!({ "configured": true, "feeds": [] }));

    // Live revocation of viewer's ops grant takes effect immediately
    fixture.grant(&viewer.2, "ops", "none");
    let revoked = fixture.https_request(
        server.map_addr,
        Some(&viewer),
        "GET",
        "/map/api/videos",
        None,
    );
    assert_eq!(revoked.status, 200);
    assert_eq!(revoked.json(), json!({ "configured": true, "feeds": [] }));

    // Granting recon reveals recon feed without revealing secret or ops
    fixture.grant(&viewer.2, "recon", "receive");
    let recon = fixture.https_request(
        server.map_addr,
        Some(&viewer),
        "GET",
        "/map/api/videos",
        None,
    );
    assert_eq!(recon.status, 200);
    let recon_feeds = recon.json()["feeds"].as_array().unwrap().clone();
    assert_eq!(recon_feeds.len(), 1);
    assert_eq!(recon_feeds[0]["uid"], "cam-recon-live");

    // Disabling viewer denies access with 403
    fixture.disable(&viewer.2);
    let disabled = fixture.https_request(
        server.map_addr,
        Some(&viewer),
        "GET",
        "/map/api/videos",
        None,
    );
    assert_eq!(disabled.status, 403);

    // Corrupting/deleting video store at runtime fails closed with 503
    let video_path = fixture.dir.path().join("videos.sqlite");
    fs::write(&video_path, b"corrupted-not-sqlite").unwrap();
    let corrupt = fixture.https_request(
        server.map_addr,
        Some(&send_only),
        "GET",
        "/map/api/videos",
        None,
    );
    assert_eq!(corrupt.status, 503);
}

#[test]
fn admin_health_auth_telemetry_stores_and_stderr_only_poll_auditing() {
    let fixture = Fixture::new();
    let admin = fixture.device("admin", true);
    let viewer = fixture.device("viewer", true);
    let sensor = fixture.device("sensor", true);
    let fed_peer = fixture.device("fed-peer", true);
    fixture.set_admin(&admin.2, true);
    fixture.grant(&admin.2, "ops", "both");
    fixture.grant(&viewer.2, "ops", "receive");
    fixture.grant(&sensor.2, "ops", "send");
    fixture.grant(&fed_peer.2, "ops", "both");

    // Pass 1: Minimal unconfigured server
    {
        let server = fixture.spawn_server(&[]);
        assert_eq!(
            fixture
                .https_request(server.map_addr, None, "GET", "/map/api/admin/health", None)
                .status,
            401
        );
        assert_eq!(
            fixture
                .https_request(
                    server.map_addr,
                    Some(&viewer),
                    "GET",
                    "/map/api/admin/health",
                    None
                )
                .status,
            403
        );
        assert_eq!(
            fixture
                .https_request(
                    server.map_addr,
                    Some(&admin),
                    "POST",
                    "/map/api/admin/health",
                    Some(b"{}"),
                )
                .status,
            405
        );
        let resp = fixture.https_request(
            server.map_addr,
            Some(&admin),
            "GET",
            "/map/api/admin/health",
            None,
        );
        assert_eq!(resp.status, 200);
        assert_eq!(resp.header("cache-control"), Some("no-store"));
        let body_str = String::from_utf8(resp.body.clone()).unwrap();
        let dir_str = fixture.dir.path().to_string_lossy();
        assert!(
            !body_str.contains(dir_str.as_ref()),
            "must not leak host path: {body_str}"
        );
        assert!(
            !body_str.contains(".sqlite"),
            "must not leak sqlite filename: {body_str}"
        );

        let j = resp.json();
        assert_eq!(j["federation"]["configured"], json!(false));
        assert_eq!(j["federation"]["linkState"], json!("unconfigured"));
        assert_eq!(j["udpIngest"]["configured"], json!(false));
        assert_eq!(j["stores"]["devices"]["configured"], json!(true));
        assert!(j["stores"]["devices"]["sizeBytes"].as_u64().unwrap() > 0);
        assert_eq!(j["stores"]["devices"]["itemCount"], json!(4));
        for key in [
            "history",
            "videos",
            "emergencies",
            "missions",
            "packages",
            "profiles",
            "plugins",
        ] {
            assert_eq!(j["stores"][key]["configured"], json!(false), "{key}");
            assert!(j["stores"][key]["sizeBytes"].is_null(), "{key}");
        }
    }

    // Pass 2: Fully configured server (UDP ingest, Federation, all 8 stores)
    fs::write(
        fixture.dir.path().join("enroll.secret"),
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    )
    .unwrap();
    fixture.cli(&[
        "enrollment",
        "grant",
        "--store",
        "devices.sqlite",
        "--name",
        "seed-kit",
        "--uid",
        "SEED-KIT",
        "--secret-file",
        "enroll.secret",
    ]);
    fixture.cli(&["mission", "init", "--store", "devices.sqlite"]);
    fixture.cli(&["package", "init", "--store", "packages.sqlite"]);
    fixture.cli(&["profile", "init", "--store", "profiles.sqlite"]);
    fixture.cli(&["plugin", "init", "--store", "plugins.sqlite"]);
    fixture.cli(&["video", "init", "--store", "videos.sqlite"]);
    fixture.cli(&[
        "video",
        "add",
        "--store",
        "videos.sqlite",
        "--uid",
        "cam-1",
        "--alias",
        "Cam One",
        "--url",
        "rtsp://10.10.0.10:8554/1",
        "--channel",
        "ops",
    ]);

    let server = fixture.spawn_server(&[
        "--https-bind",
        "127.0.0.1:0",
        "--enrollment-ca-key",
        "ca.key",
        "--missions",
        "enabled",
        "--package-store",
        "packages.sqlite",
        "--package-origin",
        "https://localhost:8443",
        "--profile-store",
        "profiles.sqlite",
        "--plugin-store",
        "plugins.sqlite",
        "--history-store",
        "history.sqlite",
        "--history-retention-hours",
        "72",
        "--video-store",
        "videos.sqlite",
        "--emergency-store",
        "emergencies.sqlite",
        "--emergency-max-age-secs",
        "3600",
        "--udp-ingest",
        "127.0.0.1:0",
        "--udp-ingest-identity",
        &sensor.2,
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
    let udp_addr = server.udp_addr.expect("UDP ingest addr");
    let fed_addr = server.fed_addr.expect("Federation addr");

    // 1. Send UDP datagrams: 1 valid, 1 malformed, then revoke sensor and send 1 denied
    let udp_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let now_z = zulu(0);
    let stale_z = zulu(300);
    let valid_cot = format!(
        r#"<event version="2.0" uid="udp-sensor-1" type="a-f-G-U-C" how="m-g" time="{now_z}" start="{now_z}" stale="{stale_z}"><point lat="35.01" lon="-109.99" hae="100" ce="10" le="10"/><detail><contact callsign="SENSOR-1"/></detail></event>"#
    );
    udp_sock.send_to(valid_cot.as_bytes(), udp_addr).unwrap();
    udp_sock.send_to(b"not-valid-xml", udp_addr).unwrap();

    // Poll until accepted=1 and malformed=1 are observed
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let h = fixture
            .https_request(
                server.map_addr,
                Some(&admin),
                "GET",
                "/map/api/admin/health",
                None,
            )
            .json();
        if h["udpIngest"]["acceptedCount"] == 1 && h["udpIngest"]["malformedCount"] == 1 {
            assert!(h["udpIngest"]["lastAcceptedAt"].as_str().is_some());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for UDP counters: {h}"
        );
        thread::sleep(Duration::from_millis(50));
    }

    // Revoke sensor send grant and send one more datagram -> deniedCount increments
    fixture.grant(&sensor.2, "ops", "none");
    udp_sock.send_to(valid_cot.as_bytes(), udp_addr).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let h = fixture
            .https_request(
                server.map_addr,
                Some(&admin),
                "GET",
                "/map/api/admin/health",
                None,
            )
            .json();
        if h["udpIngest"]["deniedCount"] == 1 {
            assert_eq!(h["udpIngest"]["acceptedCount"], json!(1));
            assert_eq!(h["udpIngest"]["malformedCount"], json!(1));
            assert_eq!(h["udpIngest"]["bindAddr"], json!(udp_addr.to_string()));
            assert_eq!(h["udpIngest"]["identity"], json!(sensor.2));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for UDP denied counter: {h}"
        );
        thread::sleep(Duration::from_millis(50));
    }

    // 2. Verify Federation link telemetry: disconnected -> connected -> disconnected
    let before_fed = fixture
        .https_request(
            server.map_addr,
            Some(&admin),
            "GET",
            "/map/api/admin/health",
            None,
        )
        .json();
    assert_eq!(before_fed["federation"]["configured"], json!(true));
    assert_eq!(before_fed["federation"]["transport"], json!("xml"));
    assert_eq!(before_fed["federation"]["channel"], json!("ops"));
    assert_eq!(before_fed["federation"]["hostname"], json!("localhost"));
    assert_eq!(before_fed["federation"]["peerIdentity"], json!(fed_peer.2));
    assert_eq!(
        before_fed["federation"]["bindAddr"],
        json!(fed_addr.to_string())
    );
    assert_eq!(before_fed["federation"]["connected"], json!(false));
    assert_eq!(before_fed["federation"]["linkState"], json!("disconnected"));

    {
        let fed_cfg = fixture.client_config(Some(&fed_peer));
        let tcp = TcpStream::connect_timeout(&fed_addr, Duration::from_secs(5)).unwrap();
        let conn =
            ClientConnection::new(fed_cfg, ServerName::try_from("localhost").unwrap()).unwrap();
        let mut tls = StreamOwned::new(conn, tcp);
        tls.write_all(valid_cot.as_bytes()).unwrap();
        tls.flush().unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let h = fixture
                .https_request(
                    server.map_addr,
                    Some(&admin),
                    "GET",
                    "/map/api/admin/health",
                    None,
                )
                .json();
            if h["federation"]["connected"] == json!(true) {
                assert_eq!(h["federation"]["linkState"], json!("connected"));
                assert!(
                    h["federation"]["lastActivityAt"]
                        .as_str()
                        .unwrap()
                        .ends_with('Z')
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for federation connected: {h}"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    // After peer closes connection, telemetry transitions back to disconnected
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let h = fixture
            .https_request(
                server.map_addr,
                Some(&admin),
                "GET",
                "/map/api/admin/health",
                None,
            )
            .json();
        if h["federation"]["connected"] == json!(false) {
            assert_eq!(h["federation"]["linkState"], json!("disconnected"));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for federation disconnected: {h}"
        );
        thread::sleep(Duration::from_millis(50));
    }

    // 3. Verify all 8 configured stores report sizeBytes & retention accurately without leaking paths
    let health_resp = fixture.https_request(
        server.map_addr,
        Some(&admin),
        "GET",
        "/map/api/admin/health",
        None,
    );
    assert_eq!(health_resp.status, 200);
    let health_raw = String::from_utf8(health_resp.body.clone()).unwrap();
    let dir_str = fixture.dir.path().to_string_lossy();
    assert!(
        !health_raw.contains(dir_str.as_ref()),
        "must not leak host path: {health_raw}"
    );
    assert!(
        !health_raw.contains(".sqlite"),
        "must not leak sqlite filename: {health_raw}"
    );
    let health = health_resp.json();
    let stores = &health["stores"];
    for key in [
        "devices",
        "history",
        "videos",
        "emergencies",
        "missions",
        "packages",
        "profiles",
        "plugins",
    ] {
        assert_eq!(stores[key]["configured"], json!(true), "{key}");
    }
    assert_eq!(stores["history"]["retentionHours"], json!(72));
    assert!(stores["history"]["sizeBytes"].as_u64().unwrap() > 0);
    assert!(stores["history"]["itemCount"].as_u64().unwrap() >= 1);
    assert_eq!(stores["emergencies"]["maxAgeSecs"], json!(3600));
    assert!(stores["emergencies"]["sizeBytes"].as_u64().unwrap() > 0);
    assert_eq!(stores["videos"]["itemCount"], json!(1));
    assert_eq!(stores["videos"]["activeCount"], json!(1));
    assert!(stores["videos"]["sizeBytes"].as_u64().unwrap() > 0);
    assert_eq!(stores["missions"]["sharedStore"], json!("devices"));
    assert!(stores["missions"]["sizeBytes"].is_null());
    for key in ["devices", "packages", "profiles", "plugins"] {
        assert!(stores[key]["sizeBytes"].as_u64().unwrap() > 0, "{key}");
    }

    // 4. Verify stderr-only poll auditing: repeated /map/api/admin/health polls NEVER append to
    //    or evict entries from the 500-entry in-memory audit ring buffer.
    let create_ch = serde_json::to_vec(&json!({ "name": "ringcheck" })).unwrap();
    let ch_resp = fixture.https_request(
        server.map_addr,
        Some(&admin),
        "POST",
        "/map/api/admin/channels",
        Some(&create_ch),
    );
    assert_eq!(ch_resp.status, 201);

    let audit_before = fixture
        .https_request(
            server.map_addr,
            Some(&admin),
            "GET",
            "/map/api/admin/audit?limit=200",
            None,
        )
        .json();
    let total_before = audit_before["totalBuffered"].as_u64().unwrap();
    let top_seq_before = audit_before["entries"][0]["seq"].as_u64().unwrap();
    assert!(
        audit_before["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event"] == "operator_channel_create" && e["outcome"] == "committed")
    );

    for _ in 0..25 {
        let poll = fixture.https_request(
            server.map_addr,
            Some(&admin),
            "GET",
            "/map/api/admin/health",
            None,
        );
        assert_eq!(poll.status, 200);
    }

    let audit_after = fixture
        .https_request(
            server.map_addr,
            Some(&admin),
            "GET",
            "/map/api/admin/audit?limit=200",
            None,
        )
        .json();
    assert_eq!(
        audit_after["totalBuffered"].as_u64().unwrap(),
        total_before,
        "health polls must not append to audit ring buffer"
    );
    assert_eq!(
        audit_after["entries"][0]["seq"].as_u64().unwrap(),
        top_seq_before,
        "health polls must not advance audit ring sequence"
    );
    assert!(
        !audit_after["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event"] == "operator_read"),
        "operator_read must never be buffered in the ring"
    );

    let stderr = server.stop_and_capture_stderr();
    assert!(
        stderr.contains("audit_v1") && stderr.contains("event=operator_read outcome=allowed"),
        "expected stderr-only operator_read audit records, got:\n{stderr}"
    );
}
