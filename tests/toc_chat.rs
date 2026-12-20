//! Integration tests for RT-38 TOC Channel GeoChat (`GET`/`POST /map/api/chat`),
//! ATAK `b-t-f` relay fan-out, inbound CoT GeoChat observation, `audit_v1` sanitization,
//! and history playback API channel isolation.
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
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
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

struct Fixture {
    dir: tempfile::TempDir,
    root: Certificate,
    issuer: Issuer<'static, KeyPair>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("rt-38-toc-chat-")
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

    fn spawn_server(&self, with_history: bool) -> RunningServer {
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
        if with_history {
            args.extend(["--history-store", "history.sqlite"]);
        }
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
        for _ in 0..4 {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Listening on ") {
                cot_addr = Some(rest.parse::<SocketAddr>().unwrap());
            } else if let Some(rest) = trimmed.strip_prefix("Browser map listening on ") {
                map_addr = Some(rest.parse::<SocketAddr>().unwrap());
            }
            if cot_addr.is_some() && map_addr.is_some() {
                break;
            }
        }
        let cot_addr = cot_addr.expect("CoT listener address");
        let map_addr = map_addr.expect("Browser map listener address");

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
            stderr_handle: Some(stderr_handle),
            stdout_drain: Some(stdout_drain),
        }
    }
}

struct RunningServer {
    child: Child,
    cot_addr: SocketAddr,
    map_addr: SocketAddr,
    stderr_handle: Option<thread::JoinHandle<String>>,
    stdout_drain: Option<thread::JoinHandle<()>>,
}

impl RunningServer {
    fn stop_and_read_stderr(mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(h) = self.stdout_drain.take() {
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
        if let Some(h) = self.stdout_drain.take() {
            let _ = h.join();
        }
        if let Some(h) = self.stderr_handle.take() {
            let _ = h.join();
        }
    }
}

struct HttpReply {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl HttpReply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "invalid JSON (status {}): {e}: {}",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }
}

fn https_request(
    addr: SocketAddr,
    config: Arc<ClientConfig>,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> HttpReply {
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
    let conn = ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap();
    let mut tls = StreamOwned::new(conn, tcp);
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n",
        addr.port()
    );
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    tls.write_all(req.as_bytes()).unwrap();
    if let Some(b) = body {
        tls.write_all(b).unwrap();
    }
    tls.flush().unwrap();
    let mut raw = Vec::new();
    let _ = tls.read_to_end(&mut raw);
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response header boundary");
    let headers = String::from_utf8_lossy(&raw[..split]).into_owned();
    let status: u16 = headers
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    HttpReply {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    }
}

type CotStream = StreamOwned<ClientConnection, TcpStream>;

fn connect_cot(addr: SocketAddr, config: Arc<ClientConfig>) -> CotStream {
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(4))).unwrap();
    let conn = ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap();
    StreamOwned::new(conn, tcp)
}

fn send_heartbeat_barrier(stream: &mut CotStream, uid: &str) -> String {
    let now = zulu(0);
    let stale = zulu(60);
    let ping = format!(
        r#"<event version="2.0" uid="{uid}" type="t-x-c-t" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="0" lon="0" hae="0" ce="0" le="0"/><detail/></event>"#
    );
    stream.write_all(ping.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let n = stream.read(&mut chunk).unwrap();
        assert!(n > 0, "unexpected EOF waiting for heartbeat echo");
        buf.extend_from_slice(&chunk[..n]);
        if let Ok(s) = std::str::from_utf8(&buf)
            && s.contains(&format!(r#"uid="{uid}""#))
        {
            return s.to_owned();
        }
    }
    panic!("timed out waiting for heartbeat echo {uid}");
}

#[test]
fn geochat_auth_csrf_validation_channel_isolation_relay_and_audit_sanitization() {
    let fx = Fixture::new();
    let ops_both = fx.device("ops-both", true);
    let ops_recv_only = fx.device("ops-recv", true);
    let ops_send_only = fx.device("ops-send", true);
    let recon_both = fx.device("recon-both", true);
    let unregistered = fx.device("unregistered", false);

    fx.set_admin(&ops_both.2, true);
    fx.grant(&ops_both.2, "ops", "both");
    fx.grant(&ops_recv_only.2, "ops", "receive");
    fx.grant(&ops_send_only.2, "ops", "send");
    fx.grant(&recon_both.2, "recon", "both");

    let server = fx.spawn_server(false);
    let origin = format!("https://localhost:{}", server.map_addr.port());

    // 1. Auth & method gating + Cache-Control: no-store
    let unauth = https_request(
        server.map_addr,
        fx.client_config(None),
        "GET",
        "/map/api/chat",
        &[],
        None,
    );
    assert_eq!(unauth.status, 401);

    let unreg = https_request(
        server.map_addr,
        fx.client_config(Some(&unregistered)),
        "GET",
        "/map/api/chat",
        &[],
        None,
    );
    assert_eq!(unreg.status, 403);

    let bad_method = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "DELETE",
        "/map/api/chat",
        &[],
        None,
    );
    assert_eq!(bad_method.status, 405);

    let initial_get = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "GET",
        "/map/api/chat",
        &[],
        None,
    );
    assert_eq!(initial_get.status, 200);
    assert!(
        initial_get
            .headers
            .to_ascii_lowercase()
            .contains("cache-control: no-store"),
        "expected Cache-Control: no-store in headers: {}",
        initial_get.headers
    );
    let init_json = initial_get.json();
    assert_eq!(init_json["messages"], json!([]));
    assert_eq!(init_json["channels"], json!(["ops"]));
    assert_eq!(init_json["sendChannels"], json!(["ops"]));

    // Unconfigured history store returns 404 { configured: false }
    let no_history = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "GET",
        "/map/api/history?format=json",
        &[],
        None,
    );
    assert_eq!(no_history.status, 404);
    assert_eq!(no_history.json()["configured"], json!(false));

    // 2. CSRF Origin & Content-Type checks
    let no_origin = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "POST",
        "/map/api/chat",
        &[("Content-Type", "application/json")],
        Some(br#"{"channel":"ops","message":"hello"}"#),
    );
    assert_eq!(no_origin.status, 403);

    let cross_origin = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "POST",
        "/map/api/chat",
        &[
            ("Origin", "https://evil.example"),
            ("Content-Type", "application/json"),
        ],
        Some(br#"{"channel":"ops","message":"hello"}"#),
    );
    assert_eq!(cross_origin.status, 403);

    let wrong_ct = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "POST",
        "/map/api/chat",
        &[("Origin", &origin), ("Content-Type", "text/plain")],
        Some(br#"{"channel":"ops","message":"hello"}"#),
    );
    assert_eq!(wrong_ct.status, 403);

    // 3. Strict unknown-field rejection & message/callsign bounds
    let post_headers = [
        ("Origin", origin.as_str()),
        ("Content-Type", "application/json"),
    ];
    let unknown_field = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "POST",
        "/map/api/chat",
        &post_headers,
        Some(br#"{"channel":"ops","message":"hello","extra":1}"#),
    );
    assert_eq!(unknown_field.status, 400);

    let empty_msg = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "POST",
        "/map/api/chat",
        &post_headers,
        Some(br#"{"channel":"ops","message":"   "}"#),
    );
    assert_eq!(empty_msg.status, 400);

    let too_long = json!({ "channel": "ops", "message": "x".repeat(501) }).to_string();
    let over_limit = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "POST",
        "/map/api/chat",
        &post_headers,
        Some(too_long.as_bytes()),
    );
    assert_eq!(over_limit.status, 400);

    let ctrl_msg = json!({ "channel": "ops", "message": "hi\u{0007}bell" }).to_string();
    let bad_ctrl = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "POST",
        "/map/api/chat",
        &post_headers,
        Some(ctrl_msg.as_bytes()),
    );
    assert_eq!(bad_ctrl.status, 400);

    let bad_callsign =
        json!({ "channel": "ops", "message": "ok", "callsign": "BAD\nCALL" }).to_string();
    let bad_cs_resp = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "POST",
        "/map/api/chat",
        &post_headers,
        Some(bad_callsign.as_bytes()),
    );
    assert_eq!(bad_cs_resp.status, 400);

    // 4. Directional send authorization: receive-only peer rejected with 403
    let recv_only_post = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_recv_only)),
        "POST",
        "/map/api/chat",
        &post_headers,
        Some(br#"{"channel":"ops","message":"unauthorized send"}"#),
    );
    assert_eq!(recv_only_post.status, 403);

    // 5. Live CoT relay fan-out + XML escaping + channel isolation
    let mut ops_cot = connect_cot(server.cot_addr, fx.client_config(Some(&ops_recv_only)));
    let mut recon_cot = connect_cot(server.cot_addr, fx.client_config(Some(&recon_both)));
    send_heartbeat_barrier(&mut ops_cot, "hb-ops-ready");
    send_heartbeat_barrier(&mut recon_cot, "hb-recon-ready");

    let secret_body = "TOC_SECRET_PAYLOAD <Alpha> & \"Bravo\" 'Charlie'\nLine 2";
    let payload = json!({
        "channel": "ops",
        "message": secret_body,
        "callsign": "TOC <HQ> & 1",
    })
    .to_string();
    let sent = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "POST",
        "/map/api/chat",
        &post_headers,
        Some(payload.as_bytes()),
    );
    assert_eq!(
        sent.status,
        201,
        "body={}",
        String::from_utf8_lossy(&sent.body)
    );
    let sent_json = sent.json();
    assert_eq!(sent_json["channel"], "ops");
    assert_eq!(sent_json["callsign"], "TOC <HQ> & 1");
    assert_eq!(sent_json["message"], secret_body);
    assert_eq!(sent_json["source"], "browser");

    // ops_recv_only CoT client receives valid ATAK b-t-f XML
    let ops_frames = send_heartbeat_barrier(&mut ops_cot, "hb-ops-after-chat");
    let chat_end = ops_frames
        .find("</event>")
        .expect("ops receiver should receive b-t-f event")
        + "</event>".len();
    let chat_xml = &ops_frames[..chat_end];
    let doc = roxmltree::Document::parse(chat_xml).expect("relayed GeoChat XML parses cleanly");
    let root = doc.root_element();
    assert_eq!(root.attribute("type"), Some("b-t-f"));
    let detail = root.children().find(|n| n.has_tag_name("detail")).unwrap();
    let chat_el = detail
        .children()
        .find(|n| n.has_tag_name("__chat"))
        .unwrap();
    assert_eq!(chat_el.attribute("chatroom"), Some("ops"));
    assert_eq!(chat_el.attribute("id"), Some("ops"));
    assert_eq!(chat_el.attribute("senderCallsign"), Some("TOC <HQ> & 1"));
    assert!(chat_el.children().any(|n| n.has_tag_name("chatgrp")));
    assert!(detail.children().any(|n| n.has_tag_name("link")));
    let remarks = detail
        .children()
        .find(|n| n.has_tag_name("remarks"))
        .unwrap();
    assert_eq!(remarks.attribute("to"), Some("ops"));
    assert!(remarks.attribute("time").unwrap().ends_with('Z'));
    assert_eq!(remarks.text(), Some(secret_body));

    // recon CoT client MUST NOT receive the ops GeoChat frame
    let recon_frames = send_heartbeat_barrier(&mut recon_cot, "hb-recon-after-chat");
    assert!(
        !recon_frames.contains("b-t-f") && !recon_frames.contains("TOC_SECRET_PAYLOAD"),
        "recon received unauthorized ops chat: {recon_frames}"
    );

    // 6. GET /map/api/chat directional channel filtering
    // ops_recv_only has receive on ops -> sees message, sendChannels=[]
    let recv_chat = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_recv_only)),
        "GET",
        "/map/api/chat",
        &[],
        None,
    )
    .json();
    assert_eq!(recv_chat["messages"].as_array().unwrap().len(), 1);
    assert_eq!(recv_chat["messages"][0]["message"], secret_body);
    assert_eq!(recv_chat["sendChannels"], json!([]));

    // ops_send_only has ONLY send on ops (no receive) -> sees NO messages, sendChannels=["ops"]
    let send_only_chat = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_send_only)),
        "GET",
        "/map/api/chat",
        &[],
        None,
    )
    .json();
    assert_eq!(send_only_chat["messages"], json!([]));
    assert_eq!(send_only_chat["sendChannels"], json!(["ops"]));

    // recon_both sees ZERO ops messages
    let recon_chat = https_request(
        server.map_addr,
        fx.client_config(Some(&recon_both)),
        "GET",
        "/map/api/chat",
        &[],
        None,
    )
    .json();
    assert_eq!(recon_chat["messages"], json!([]));
    assert_eq!(recon_chat["sendChannels"], json!(["recon"]));

    // 7. Inbound ATAK mTLS CoT b-t-f observation (and ignoring b-t-f-d-d delivery receipts)
    let mut ops_sender_cot = connect_cot(server.cot_addr, fx.client_config(Some(&ops_send_only)));
    let now = zulu(0);
    let stale = zulu(300);
    let inbound_chat = format!(
        r#"<event version="2.0" uid="GeoChat.ATAK-1.All.msg-1" type="b-t-f" time="{now}" start="{now}" stale="{stale}" how="h-g-i-g-o"><point lat="0" lon="0" hae="9999999" ce="9999999" le="9999999"/><detail><__chat chatroom="All Chat Rooms" id="All Chat Rooms" messageId="atak-msg-1" senderCallsign="BRAVO-2"/><remarks to="All Chat Rooms" time="{now}">Inbound from ATAK</remarks></detail></event>"#
    );
    let receipt = format!(
        r#"<event version="2.0" uid="GeoChat.ATAK-1.receipt" type="b-t-f-d-d" time="{now}" start="{now}" stale="{stale}" how="h-g-i-g-o"><point lat="0" lon="0" hae="9999999" ce="9999999" le="9999999"/><detail><remarks>Delivered</remarks></detail></event>"#
    );
    ops_sender_cot
        .write_all((inbound_chat + &receipt).as_bytes())
        .unwrap();
    ops_sender_cot.flush().unwrap();
    send_heartbeat_barrier(&mut ops_sender_cot, "hb-sender-done");

    let after_inbound = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_recv_only)),
        "GET",
        "/map/api/chat",
        &[],
        None,
    )
    .json();
    let msgs = after_inbound["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 2, "delivery receipt must be ignored: {msgs:?}");
    assert_eq!(msgs[1]["callsign"], "BRAVO-2");
    assert_eq!(msgs[1]["message"], "Inbound from ATAK");
    assert_eq!(msgs[1]["source"], "cot");
    assert_eq!(msgs[1]["channel"], "ops");

    // recon still sees 0 messages
    let recon_after_inbound = https_request(
        server.map_addr,
        fx.client_config(Some(&recon_both)),
        "GET",
        "/map/api/chat",
        &[],
        None,
    )
    .json();
    assert_eq!(recon_after_inbound["messages"], json!([]));

    // Revoking ops_recv_only's receive grant immediately hides all ops messages
    fx.grant(&ops_recv_only.2, "ops", "none");
    let after_revoke = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_recv_only)),
        "GET",
        "/map/api/chat",
        &[],
        None,
    )
    .json();
    assert_eq!(after_revoke["messages"], json!([]));

    // 8. Audit ring verification (browser_chat actor=peer, sent + send_denied, zero body leakage)
    let audit_resp = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "GET",
        "/map/api/admin/audit?event=browser_chat",
        &[],
        None,
    );
    assert_eq!(audit_resp.status, 200);
    let audit_json = audit_resp.json();
    let entries = audit_json["entries"].as_array().unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e["outcome"] == "sent" && e["actor"] == "peer"),
        "expected buffered browser_chat sent peer entry: {entries:?}"
    );
    assert!(
        entries
            .iter()
            .any(|e| e["outcome"] == "send_denied" && e["actor"] == "peer"),
        "expected buffered browser_chat send_denied peer entry: {entries:?}"
    );

    // 9. Ring buffer cap (MAX_CHAT_MESSAGES = 200)
    for i in 0..205 {
        let body = json!({ "channel": "ops", "message": format!("ring-msg-{i}") }).to_string();
        let resp = https_request(
            server.map_addr,
            fx.client_config(Some(&ops_both)),
            "POST",
            "/map/api/chat",
            &post_headers,
            Some(body.as_bytes()),
        );
        assert_eq!(resp.status, 201);
    }
    let capped = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_both)),
        "GET",
        "/map/api/chat",
        &[],
        None,
    )
    .json();
    let capped_msgs = capped["messages"].as_array().unwrap();
    assert_eq!(capped_msgs.len(), 200);
    assert_eq!(capped_msgs[0]["message"], "ring-msg-5");
    assert_eq!(capped_msgs[199]["message"], "ring-msg-204");

    // Disabled device gets 403
    fx.disable(&ops_send_only.2);
    let disabled_resp = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_send_only)),
        "GET",
        "/map/api/chat",
        &[],
        None,
    );
    assert_eq!(disabled_resp.status, 403);

    drop(ops_cot);
    drop(recon_cot);
    drop(ops_sender_cot);
    let stderr = server.stop_and_read_stderr();
    assert!(
        !stderr.contains("TOC_SECRET_PAYLOAD"),
        "audit/stderr leaked GeoChat message body!"
    );
    assert!(
        !stderr.contains("Inbound from ATAK"),
        "audit/stderr leaked inbound GeoChat message body!"
    );
    assert!(
        stderr.contains("event=browser_chat outcome=sent actor=peer"),
        "expected sanitized browser_chat audit_v1 line in stderr: {stderr}"
    );
}

#[test]
fn history_playback_and_trails_api_respects_channel_isolation() {
    let fx = Fixture::new();
    let ops_sender = fx.device("ops-sender", true);
    let recon_sender = fx.device("recon-sender", true);
    let ops_viewer = fx.device("ops-viewer", true);

    fx.grant(&ops_sender.2, "ops", "send");
    fx.grant(&recon_sender.2, "recon", "send");
    fx.grant(&ops_viewer.2, "ops", "receive");

    let server = fx.spawn_server(true);
    let mut s_ops = connect_cot(server.cot_addr, fx.client_config(Some(&ops_sender)));
    let mut s_recon = connect_cot(server.cot_addr, fx.client_config(Some(&recon_sender)));

    for (step, (lat, lon)) in [(35.001, -109.995), (35.004, -109.991), (35.008, -109.987)]
        .into_iter()
        .enumerate()
    {
        let now = zulu(0);
        let stale = zulu(300);
        let ops_ev = format!(
            r#"<event version="2.0" uid="tr-ops-1" type="a-f-G-U-C" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="{lat:.6}" lon="{lon:.6}" hae="100" ce="10" le="10"/><detail><contact callsign="ALPHA-1"/></detail></event>"#
        );
        s_ops.write_all(ops_ev.as_bytes()).unwrap();
        s_ops.flush().unwrap();
        send_heartbeat_barrier(&mut s_ops, &format!("hb-ops-{step}"));

        let recon_ev = format!(
            r#"<event version="2.0" uid="tr-recon-1" type="a-h-A-M-F" time="{now}" start="{now}" stale="{stale}" how="m-g"><point lat="{:.6}" lon="{:.6}" hae="200" ce="10" le="10"/><detail><contact callsign="BANDIT-9"/></detail></event>"#,
            lat + 0.02,
            lon - 0.02
        );
        s_recon.write_all(recon_ev.as_bytes()).unwrap();
        s_recon.flush().unwrap();
        send_heartbeat_barrier(&mut s_recon, &format!("hb-recon-{step}"));
    }

    // Tracks snapshot reports historyConfigured: true
    let tracks_resp = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_viewer)),
        "GET",
        "/map/api/tracks",
        &[],
        None,
    );
    assert_eq!(tracks_resp.status, 200);
    assert_eq!(tracks_resp.json()["historyConfigured"], json!(true));

    // Playback JSON query returns only ops records chronologically
    let json_resp = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_viewer)),
        "GET",
        "/map/api/history?format=json&limit=5000",
        &[],
        None,
    );
    assert_eq!(json_resp.status, 200);
    let hist = json_resp.json();
    assert_eq!(hist["configured"], json!(true));
    let recs = hist["records"].as_array().unwrap();
    assert_eq!(recs.len(), 3);
    assert!(
        recs.iter()
            .all(|r| r["channel"] == "ops" && r["callsign"] == "ALPHA-1")
    );

    // Trails GeoJSON query produces a LineString for ALPHA-1 and zero recon features
    let gj_resp = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_viewer)),
        "GET",
        "/map/api/history?format=geojson&limit=5000",
        &[],
        None,
    );
    assert_eq!(gj_resp.status, 200);
    let gj = gj_resp.json();
    let features = gj["features"].as_array().unwrap();
    assert!(
        features
            .iter()
            .any(|f| f["geometry"]["type"] == "LineString" && f["properties"]["channel"] == "ops")
    );
    assert!(
        features
            .iter()
            .all(|f| f["properties"]["channel"] != "recon")
    );

    // Explicit query for unauthorized channel returns 403
    let forbidden = https_request(
        server.map_addr,
        fx.client_config(Some(&ops_viewer)),
        "GET",
        "/map/api/history?format=json&channel=recon",
        &[],
        None,
    );
    assert_eq!(forbidden.status, 403);
}
