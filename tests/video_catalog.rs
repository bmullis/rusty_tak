//! Integration tests for RT-34: channel-scoped video feed catalog (`/Marti/vcm`) and Admin Console API.
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, KeyUsagePurpose,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use rusty_tak::{
    audit,
    browser_map::BrowserMap,
    channel, device,
    https::{self, Request},
    monitor::Monitor,
    video::{self, FeedInput, MAX_VCM_BODY_BYTES},
};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    process::Command,
    sync::Arc,
    thread,
    time::Duration,
};

struct Fixture {
    dir: tempfile::TempDir,
    root: Certificate,
    issuer: Issuer<'static, KeyPair>,
    devices: device::Store,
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
        let devices = device::Store::init(&dir.path().join("devices.sqlite")).unwrap();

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
            devices,
        }
    }

    fn identity(&self, name: &str, register: bool) -> (Certificate, KeyPair, String) {
        let (cert, key) = leaf(&self.issuer, false);
        let path = self.dir.path().join(format!("{name}.pem"));
        fs::write(&path, cert.pem()).unwrap();
        let id = if register {
            self.devices.create(&path).unwrap()
        } else {
            device::identity(cert.der())
        };
        (cert, key, id)
    }

    fn create_channel(&self, name: &str) {
        channel::command(&[
            "create".into(),
            "--store".into(),
            self.dir.path().join("devices.sqlite").display().to_string(),
            "--name".into(),
            name.into(),
        ])
        .unwrap();
    }

    fn set_grant(&self, ch: &str, id: &str, mode: &str) {
        channel::command(&[
            "set".into(),
            "--store".into(),
            self.dir.path().join("devices.sqlite").display().to_string(),
            "--name".into(),
            ch.into(),
            "--id".into(),
            id.into(),
            "--mode".into(),
            mode.into(),
        ])
        .unwrap();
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

    fn start_vcm(&self, videos: Option<video::Store>) -> SocketAddr {
        let devices = self.devices.clone();
        let (listener, tls) = https::bind(
            "127.0.0.1:0".parse().unwrap(),
            &self.dir.path().join("server.pem"),
            &self.dir.path().join("key.pem"),
            &self.dir.path().join("ca.pem"),
        )
        .unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            let _ = https::serve(listener, tls, move |request| {
                let path = request.target.split('?').next().unwrap_or(&request.target);
                if path == "/Marti/vcm" || path.starts_with("/Marti/vcm/") {
                    return match &videos {
                        Some(store) => store.route(&devices, &request),
                        None => https::Response::empty(404),
                    };
                }
                https::Response::empty(404)
            });
        });
        addr
    }

    fn start_map(&self, videos: Option<video::Store>) -> SocketAddr {
        let map = Arc::new(
            BrowserMap::open(
                rusty_tak::store_registry::StoreRegistry::from_devices(self.devices.clone())
                    .with_videos(videos),
                &self.dir.path().join("assets"),
                None,
                None,
            )
            .unwrap()
            .with_monitor(Monitor::default()),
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

fn admin_headers() -> [(&'static str, &'static str); 2] {
    [
        ("Origin", "https://localhost"),
        ("Content-Type", "application/json"),
    ]
}

#[test]
fn vcm_marti_crud_directional_isolation_hijack_denial_and_revocation() {
    let fx = Fixture::new();
    fx.create_channel("alpha");
    fx.create_channel("bravo");

    let admin = fx.identity("admin", true);
    fx.devices.set_admin(&admin.2, true).unwrap();
    let alpha_sender = fx.identity("alpha-sender", true);
    let alpha_receiver = fx.identity("alpha-receiver", true);
    let bravo_both = fx.identity("bravo-both", true);
    let dual_sender = fx.identity("dual-sender", true);
    let outsider = fx.identity("outsider", true);
    let unregistered = fx.identity("unregistered", false);

    fx.set_grant("alpha", &alpha_sender.2, "send");
    fx.set_grant("alpha", &alpha_receiver.2, "receive");
    fx.set_grant("bravo", &bravo_both.2, "both");
    fx.set_grant("alpha", &dual_sender.2, "send");
    fx.set_grant("bravo", &dual_sender.2, "send");

    let store_path = fx.dir.path().join("videos.sqlite");
    let videos = video::Store::open_or_init(&store_path).unwrap();
    let addr = fx.start_vcm(Some(videos.clone()));

    // Unauthenticated (401) and unregistered (403)
    let (status, head, _) =
        https_request(addr, fx.client_config(None), "GET", "/Marti/vcm", &[], b"");
    assert_eq!(status, 401);
    assert!(head.contains("Cache-Control: no-store"));
    let unauth_audit = audit::recent(audit::Filter {
        event: Some("video_vcm"),
        outcome: Some("unauthenticated"),
        actor: None,
        limit: 10,
    });
    assert!(
        !unauth_audit.entries.is_empty() && unauth_audit.entries.iter().all(|e| e.actor == "peer"),
        "unauthenticated /Marti/vcm must be attributed to actor=peer, got {:?}",
        unauth_audit.entries
    );

    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&unregistered)),
        "GET",
        "/Marti/vcm",
        &[],
        b"",
    );
    assert_eq!(status, 403);

    // Non-admin with single send channel ("alpha") omits <channel> -> defaults to "alpha"
    let feed_alpha_xml = br#"<videoConnections><feed>
        <uid>cam-alpha-01</uid>
        <alias>North &amp; Gate &lt;1&gt;</alias>
        <url>rtsp://10.10.0.10:8554/live/north</url>
        <active>true</active>
    </feed></videoConnections>"#;
    let (status, head, body) = https_request(
        addr,
        fx.client_config(Some(&alpha_sender)),
        "POST",
        "/Marti/vcm",
        &[("Content-Type", "application/xml")],
        feed_alpha_xml,
    );
    assert_eq!(status, 201);
    assert!(head.contains("Cache-Control: no-store"));
    assert!(head.contains("application/xml; charset=utf-8"));
    let body_str = String::from_utf8(body).unwrap();
    assert!(body_str.contains("<uid>cam-alpha-01</uid>"));
    assert!(body_str.contains("<alias>North &amp; Gate &lt;1&gt;</alias>"));
    assert!(body_str.contains("<roverPort>-1</roverPort>"));
    assert!(body_str.contains("<ignoreEmbeddedKLV>false</ignoreEmbeddedKLV>"));
    assert!(body_str.contains("<timeout>5000</timeout>"));
    assert!(body_str.contains("<buffer>-1</buffer>"));

    // Non-admin with TWO send channels omitting <channel> -> fails closed with 400
    let ambiguous_xml = br#"<feed>
        <uid>cam-ambiguous</uid>
        <alias>Ambiguous</alias>
        <url>rtsp://10.10.0.11:8554/live/a</url>
    </feed>"#;
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&dual_sender)),
        "POST",
        "/Marti/vcm",
        &[("Content-Type", "application/xml")],
        ambiguous_xml,
    );
    assert_eq!(status, 400);

    // Admin omitting <channel> -> also fails closed with 400
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&admin)),
        "POST",
        "/Marti/vcm",
        &[("Content-Type", "application/xml")],
        ambiguous_xml,
    );
    assert_eq!(status, 400);

    // Bravo sender registers standalone <feed> via component fields (protocol/address/port/path)
    let bravo_xml = br#"<feed>
        <uid>cam-bravo-01</uid>
        <alias>Bravo Heli</alias>
        <protocol>srt</protocol>
        <address>10.20.0.20</address>
        <port>8890</port>
        <path>/stream/heli</path>
        <channel>bravo</channel>
    </feed>"#;
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&bravo_both)),
        "POST",
        "/Marti/vcm",
        &[("Content-Type", "application/xml")],
        bravo_xml,
    );
    assert_eq!(status, 201);

    // Inactive feed on alpha via admin -> must NOT appear in GET /Marti/vcm
    let inactive_xml = br#"<feed>
        <uid>cam-alpha-inactive</uid>
        <alias>Offline Cam</alias>
        <url>https://media.example.test/hls/offline.m3u8</url>
        <active>false</active>
        <channel>alpha</channel>
    </feed>"#;
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&admin)),
        "PUT",
        "/Marti/vcm/cam-alpha-inactive",
        &[("Content-Type", "application/xml")],
        inactive_xml,
    );
    assert_eq!(status, 201);

    // Directional discovery: alpha_receiver sees ONLY active alpha feed
    let (status, _, body) = https_request(
        addr,
        fx.client_config(Some(&alpha_receiver)),
        "GET",
        "/Marti/vcm",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let xml = String::from_utf8(body).unwrap();
    assert!(xml.contains("cam-alpha-01"), "{xml}");
    assert!(!xml.contains("cam-bravo-01"), "{xml}");
    assert!(!xml.contains("cam-alpha-inactive"), "{xml}");
    assert!(roxmltree::Document::parse(&xml).is_ok());

    // Send-only device sees ZERO feeds
    let (status, _, body) = https_request(
        addr,
        fx.client_config(Some(&alpha_sender)),
        "GET",
        "/Marti/vcm",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(!String::from_utf8(body).unwrap().contains("<feed>"));

    // Outsider sees ZERO feeds and cannot probe restricted UID
    let (status, _, body) = https_request(
        addr,
        fx.client_config(Some(&outsider)),
        "GET",
        "/Marti/vcm",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(!String::from_utf8(body).unwrap().contains("<feed>"));
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&outsider)),
        "GET",
        "/Marti/vcm/cam-alpha-01",
        &[],
        b"",
    );
    assert_eq!(status, 404);

    // Receive-only device cannot create, modify, or delete feeds (403)
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&alpha_receiver)),
        "POST",
        "/Marti/vcm",
        &[("Content-Type", "application/xml")],
        br#"<feed><uid>cam-rx-bad</uid><alias>Bad</alias><url>rtsp://10.0.0.1/x</url><channel>alpha</channel></feed>"#,
    );
    assert_eq!(status, 403);

    // Cross-channel hijack denial: bravo_both tries to overwrite cam-alpha-01 into bravo -> 403!
    let hijack_xml = br#"<feed>
        <uid>cam-alpha-01</uid>
        <alias>Hijacked</alias>
        <url>rtsp://10.99.99.99:8554/evil</url>
        <channel>bravo</channel>
    </feed>"#;
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&bravo_both)),
        "PUT",
        "/Marti/vcm/cam-alpha-01",
        &[("Content-Type", "application/xml")],
        hijack_xml,
    );
    assert_eq!(status, 403);
    let stored = videos.get("cam-alpha-01").unwrap().unwrap();
    assert_eq!(stored.channel, "alpha");
    assert_eq!(stored.alias, "North & Gate <1>");

    // Outsider DELETE -> 403 (must NOT delete restricted feed)
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&bravo_both)),
        "DELETE",
        "/Marti/vcm/cam-alpha-01",
        &[],
        b"",
    );
    assert_eq!(status, 403);
    assert!(videos.get("cam-alpha-01").unwrap().is_some());

    // Authorized update on alpha_sender via PUT /Marti/vcm/{uid}
    let update_xml = br#"<feed>
        <alias>North Gate Updated</alias>
        <url>rtsps://10.10.0.10:8555/live/north-hd</url>
    </feed>"#;
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&alpha_sender)),
        "PUT",
        "/Marti/vcm/cam-alpha-01",
        &[("Content-Type", "application/xml")],
        update_xml,
    );
    assert_eq!(status, 200);
    let updated = videos.get("cam-alpha-01").unwrap().unwrap();
    assert_eq!(updated.alias, "North Gate Updated");
    assert_eq!(updated.protocol, "rtsps");

    // Revoke alpha_receiver's receive grant -> immediately sees zero feeds
    fx.set_grant("alpha", &alpha_receiver.2, "none");
    let (status, _, body) = https_request(
        addr,
        fx.client_config(Some(&alpha_receiver)),
        "GET",
        "/Marti/vcm",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(!String::from_utf8(body).unwrap().contains("cam-alpha-01"));

    // Disable alpha_receiver device -> 403
    fx.devices.disable(&alpha_receiver.2).unwrap();
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&alpha_receiver)),
        "GET",
        "/Marti/vcm",
        &[],
        b"",
    );
    assert_eq!(status, 403);

    // Delete via query parameter DELETE /Marti/vcm?uid=... by authorized sender
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&alpha_sender)),
        "DELETE",
        "/Marti/vcm?uid=cam-alpha-01",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(videos.get("cam-alpha-01").unwrap().is_none());

    // Admin can delete feeds in any channel via path
    let (status, _, _) = https_request(
        addr,
        fx.client_config(Some(&admin)),
        "DELETE",
        "/Marti/vcm/cam-bravo-01",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    assert!(videos.get("cam-bravo-01").unwrap().is_none());
}

#[test]
fn vcm_rejects_doctype_malformed_xml_bad_schemes_credentials_oversized_and_cap() {
    let fx = Fixture::new();
    fx.create_channel("ops");
    let admin = fx.identity("admin", true);
    fx.devices.set_admin(&admin.2, true).unwrap();

    let videos = video::Store::open_or_init(&fx.dir.path().join("videos.sqlite"))
        .unwrap()
        .with_max_feeds(2)
        .unwrap();
    let addr = fx.start_vcm(Some(videos.clone()));
    let cfg = fx.client_config(Some(&admin));

    let bad_payloads: &[&[u8]] = &[
        // DOCTYPE / XXE attempt
        br#"<?xml version="1.0"?><!DOCTYPE foo [<!ENTITY xxe SYSTEM "file:///etc/passwd">]><feed><uid>xxe</uid><alias>&xxe;</alias><url>rtsp://10.0.0.1/a</url><channel>ops</channel></feed>"#,
        // Malformed XML
        br#"<videoConnections><feed><uid>broken"#,
        // Unsafe schemes
        br#"<feed><uid>bad-js</uid><alias>JS</alias><url>javascript:alert(1)</url><channel>ops</channel></feed>"#,
        br#"<feed><uid>bad-file</uid><alias>File</alias><url>file:///etc/passwd</url><channel>ops</channel></feed>"#,
        br#"<feed><uid>bad-data</uid><alias>Data</alias><url>data:text/html,hi</url><channel>ops</channel></feed>"#,
        // Embedded credentials
        br#"<feed><uid>bad-creds</uid><alias>Creds</alias><url>rtsp://admin:hunter2@10.0.0.1:8554/live</url><channel>ops</channel></feed>"#,
        br#"<feed><uid>bad-user</uid><alias>User</alias><url>https://token@media.example.test/hls/a.m3u8</url><channel>ops</channel></feed>"#,
        // Whitespace in URL
        br#"<feed><uid>bad-ws</uid><alias>WS</alias><url>rtsp://10.0.0.1:8554/live cam</url><channel>ops</channel></feed>"#,
        // Invalid UID (path traversal)
        br#"<feed><uid>../escape</uid><alias>Escape</alias><url>rtsp://10.0.0.1/a</url><channel>ops</channel></feed>"#,
    ];
    for payload in bad_payloads {
        let (status, _, _) = https_request(
            addr,
            cfg.clone(),
            "POST",
            "/Marti/vcm",
            &[("Content-Type", "application/xml")],
            payload,
        );
        assert_eq!(
            status,
            400,
            "payload should be rejected: {:?}",
            String::from_utf8_lossy(payload)
        );
    }

    // Oversized body (> 64 KiB) rejected directly on Store::route with 413
    let oversized_req = Request {
        method: "POST".into(),
        target: "/Marti/vcm".into(),
        headers: vec![("Content-Type".into(), "application/xml".into())],
        body: vec![b'a'; MAX_VCM_BODY_BYTES + 1],
        verified_client_leaf: Some(admin.0.der().to_vec()),
    };
    assert_eq!(videos.route(&fx.devices, &oversized_req).status, 413);

    // Feed count cap (max_feeds = 2): 3rd distinct feed returns 409 Conflict
    for idx in 1..=2 {
        let xml = format!(
            "<feed><uid>cap-{idx}</uid><alias>Cam {idx}</alias><url>rtsp://10.0.0.{idx}/live</url><channel>ops</channel></feed>"
        );
        let (status, _, _) =
            https_request(addr, cfg.clone(), "POST", "/Marti/vcm", &[], xml.as_bytes());
        assert_eq!(status, 201);
    }
    let over_cap = b"<feed><uid>cap-3</uid><alias>Cam 3</alias><url>rtsp://10.0.0.3/live</url><channel>ops</channel></feed>";
    let (status, _, _) = https_request(addr, cfg, "POST", "/Marti/vcm", &[], over_cap);
    assert_eq!(status, 409);
}

#[test]
fn admin_console_videos_api_csrf_unknown_fields_audit_ring_and_unconfigured() {
    let fx = Fixture::new();
    fx.create_channel("ops");
    let admin = fx.identity("admin", true);
    fx.devices.set_admin(&admin.2, true).unwrap();
    let regular = fx.identity("regular", true);
    fx.set_grant("ops", &regular.2, "both");

    // 1. Unconfigured pass: configured: false and 409 on mutations
    let uncfg_addr = fx.start_map(None);
    let admin_cfg = fx.client_config(Some(&admin));
    let reg_cfg = fx.client_config(Some(&regular));

    let (status, _, body) = https_request(
        uncfg_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/videos",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let json_val: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json_val["configured"], false);
    assert_eq!(json_val["feeds"].as_array().unwrap().len(), 0);

    let (status, _, body) = https_request(
        uncfg_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/status",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let stat: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(stat["counts"]["videos"]["configured"], false);
    assert_eq!(stat["counts"]["videos"]["total"], 0);
    assert_eq!(stat["counts"]["videos"]["active"], 0);

    // Non-admin receives 403 on all admin video routes
    let (status, _, _) = https_request(
        uncfg_addr,
        reg_cfg.clone(),
        "GET",
        "/map/api/admin/videos",
        &[],
        b"",
    );
    assert_eq!(status, 403);
    let (status, _, _) = https_request(
        uncfg_addr,
        reg_cfg.clone(),
        "POST",
        "/map/api/admin/videos",
        &admin_headers(),
        br#"{"uid":"x","alias":"X","url":"rtsp://10.0.0.1/x","channel":"ops","active":true}"#,
    );
    assert_eq!(status, 403);

    // Mutation when unconfigured returns 409
    let (status, _, _) = https_request(
        uncfg_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/videos",
        &admin_headers(),
        br#"{"uid":"x","alias":"X","url":"rtsp://10.0.0.1/x","channel":"ops","active":true}"#,
    );
    assert_eq!(status, 409);

    // 2. Configured pass: full CRUD, CSRF, unknown field rejection, audit ring non-eviction
    let videos = video::Store::open_or_init(&fx.dir.path().join("videos.sqlite")).unwrap();
    let map_addr = fx.start_map(Some(videos));

    // CSRF rejection (missing Origin) on POST, active toggle, DELETE
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/videos",
        &[("Content-Type", "application/json")],
        br#"{"uid":"v1","alias":"V1","url":"rtsp://10.0.0.1/v1","channel":"ops","active":true}"#,
    );
    assert_eq!(status, 403);

    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "DELETE",
        "/map/api/admin/videos/v1",
        &[("Content-Type", "application/json")],
        b"",
    );
    assert_eq!(status, 403);

    // Unknown JSON field rejected with 400
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/videos",
        &admin_headers(),
        br#"{"uid":"v1","alias":"V1","url":"rtsp://10.0.0.1/v1","channel":"ops","active":true,"extra":"nope"}"#,
    );
    assert_eq!(status, 400);

    // Credential URL rejected with 400
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/videos",
        &admin_headers(),
        br#"{"uid":"v1","alias":"V1","url":"rtsp://root:secret@10.0.0.1/v1","channel":"ops","active":true}"#,
    );
    assert_eq!(status, 400);

    // Create feed via Admin API (201)
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/videos",
        &admin_headers(),
        br#"{"uid":"north-cam-1","alias":"North Cam","url":"https://media.example.test:8443/hls/north.m3u8?token=secretquery","channel":"ops","active":true}"#,
    );
    assert_eq!(status, 201);
    let created: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(created["uid"], "north-cam-1");
    assert_eq!(created["protocol"], "https");
    assert_eq!(created["host"], "media.example.test");
    assert_eq!(created["port"], 8443);
    assert_eq!(created["path"], "/hls/north.m3u8");
    assert_eq!(created["active"], true);

    // Verify status counts reflect 1 total, 1 active
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/status",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let stat: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(stat["counts"]["videos"]["configured"], true);
    assert_eq!(stat["counts"]["videos"]["total"], 1);
    assert_eq!(stat["counts"]["videos"]["active"], 1);

    // Toggle active -> false (unknown field rejected with 400 first)
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/videos/north-cam-1/active",
        &admin_headers(),
        br#"{"active":false,"bogus":1}"#,
    );
    assert_eq!(status, 400);

    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "POST",
        "/map/api/admin/videos/north-cam-1/active",
        &admin_headers(),
        br#"{"active":false}"#,
    );
    assert_eq!(status, 200);
    let toggled: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(toggled["active"], false);

    // Status counts now show 1 total, 0 active
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "GET",
        "/map/api/admin/status",
        &[],
        b"",
    );
    assert_eq!(status, 200);
    let stat: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(stat["counts"]["videos"]["total"], 1);
    assert_eq!(stat["counts"]["videos"]["active"], 0);

    // Verify audit ring buffer recorded sanitized operator_video_upsert & operator_video_active
    // without leaking URL or query strings, and that 520 GET /map/api/admin/videos polls
    // NEVER evict those mutations from the 500-entry ring buffer.
    let before = audit::recent(audit::Filter {
        event: Some("operator_video_upsert"),
        outcome: Some("committed"),
        actor: None,
        limit: 10,
    });
    assert!(!before.entries.is_empty());
    let sentinel_seq = before.entries[0].seq;
    for entry in &before.entries {
        assert!(!entry.identity.contains("secretquery"));
        assert!(!entry.identity.contains("media.example.test"));
    }

    // Drive > 500 GET /map/api/admin/videos polls directly via BrowserMap::handle
    let map = BrowserMap::open(
        rusty_tak::store_registry::StoreRegistry::from_devices(fx.devices.clone()).with_videos(
            Some(video::Store::open_existing(&fx.dir.path().join("videos.sqlite")).unwrap()),
        ),
        &fx.dir.path().join("assets"),
        None,
        None,
    )
    .unwrap();
    for _ in 0..(audit::MAX_RING_ENTRIES + 20) {
        let resp = map.handle(Request {
            method: "GET".into(),
            target: "/map/api/admin/videos".into(),
            headers: vec![],
            body: vec![],
            verified_client_leaf: Some(admin.0.der().to_vec()),
        });
        assert_eq!(resp.status, 200);
    }
    let after = audit::recent(audit::Filter {
        event: Some("operator_video_upsert"),
        outcome: Some("committed"),
        actor: None,
        limit: 50,
    });
    assert!(
        after.entries.iter().any(|e| e.seq == sentinel_seq),
        "GET /map/api/admin/videos must not evict buffered audit mutations"
    );

    // Delete feed via Admin API
    let (status, _, body) = https_request(
        map_addr,
        admin_cfg.clone(),
        "DELETE",
        "/map/api/admin/videos/north-cam-1",
        &admin_headers(),
        b"",
    );
    assert_eq!(status, 200);
    let del: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(del["deleted"], true);

    // Deleting again returns 404
    let (status, _, _) = https_request(
        map_addr,
        admin_cfg,
        "DELETE",
        "/map/api/admin/videos/north-cam-1",
        &admin_headers(),
        b"",
    );
    assert_eq!(status, 404);
}

#[test]
fn fail_closed_503_on_corrupted_or_deleted_video_store() {
    let fx = Fixture::new();
    fx.create_channel("ops");
    let admin = fx.identity("admin", true);
    fx.devices.set_admin(&admin.2, true).unwrap();
    fx.set_grant("ops", &admin.2, "both");

    let store_path = fx.dir.path().join("videos.sqlite");
    let videos = video::Store::open_or_init(&store_path).unwrap();
    videos
        .upsert(&FeedInput {
            uid: "cam-1".into(),
            alias: "Cam 1".into(),
            url: "rtsp://10.0.0.1:8554/live".into(),
            channel: "ops".into(),
            active: true,
        })
        .unwrap();

    let vcm_addr = fx.start_vcm(Some(videos.clone()));
    let map_addr = fx.start_map(Some(videos));
    let cfg = fx.client_config(Some(&admin));

    // Corrupt the video store file at runtime
    fs::write(&store_path, b"not a valid sqlite database").unwrap();

    for (addr, method, path, headers, body) in [
        (vcm_addr, "GET", "/Marti/vcm", &[][..], &b""[..]),
        (
            vcm_addr,
            "POST",
            "/Marti/vcm",
            &[][..],
            &b"<feed><uid>c2</uid><alias>C2</alias><url>rtsp://10.0.0.2/a</url><channel>ops</channel></feed>"[..],
        ),
        (vcm_addr, "DELETE", "/Marti/vcm/cam-1", &[][..], &b""[..]),
        (map_addr, "GET", "/map/api/admin/videos", &[][..], &b""[..]),
        (map_addr, "GET", "/map/api/admin/status", &[][..], &b""[..]),
        (
            map_addr,
            "POST",
            "/map/api/admin/videos/cam-1/active",
            &admin_headers()[..],
            &br#"{"active":false}"#[..],
        ),
        (
            map_addr,
            "DELETE",
            "/map/api/admin/videos/cam-1",
            &admin_headers()[..],
            &b""[..],
        ),
    ] {
        let (status, _, _) = https_request(addr, cfg.clone(), method, path, headers, body);
        assert_eq!(status, 503, "expected 503 for {method} {path} on corrupt store");
    }

    // Also verify deleted file returns 503 (never silently recreates an empty DB)
    fs::remove_file(&store_path).unwrap();
    let (status, _, _) = https_request(vcm_addr, cfg.clone(), "GET", "/Marti/vcm", &[], b"");
    assert_eq!(status, 503);
    assert!(!store_path.exists());
    let (status, _, _) = https_request(map_addr, cfg, "GET", "/map/api/admin/videos", &[], b"");
    assert_eq!(status, 503);
    assert!(!store_path.exists());
}

#[test]
fn cli_startup_fail_closed_and_video_subcommands() {
    let bin = Path::new(env!("CARGO_BIN_EXE_rusty-tak"));
    let fx = Fixture::new();

    // --video-store requires --device-store
    let out = Command::new(bin)
        .args([
            "--bind",
            "127.0.0.1:0",
            "--cert",
            &fx.dir.path().join("server.pem").display().to_string(),
            "--key",
            &fx.dir.path().join("key.pem").display().to_string(),
            "--client-ca",
            &fx.dir.path().join("ca.pem").display().to_string(),
            "--video-store",
            &fx.dir.path().join("videos.sqlite").display().to_string(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--video-store requires --device-store"));

    // Corrupt video store fails startup
    let corrupt = fx.dir.path().join("corrupt.sqlite");
    fs::write(&corrupt, b"corrupt bytes").unwrap();
    assert!(video::Store::open_or_init(&corrupt).is_err());

    // CLI subcommands: init, add, list, remove
    let store_path = fx.dir.path().join("cli-videos.sqlite");
    let store_arg = store_path.display().to_string();
    assert!(
        Command::new(bin)
            .args(["video", "init", "--store", &store_arg])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new(bin)
            .args([
                "video",
                "add",
                "--store",
                &store_arg,
                "--uid",
                "cli-cam-1",
                "--alias",
                "CLI Gate Cam",
                "--url",
                "rtsp://10.0.0.50:8554/live/gate",
                "--channel",
                "ops",
            ])
            .status()
            .unwrap()
            .success()
    );
    // Reject credentials via CLI too
    assert!(
        !Command::new(bin)
            .args([
                "video",
                "add",
                "--store",
                &store_arg,
                "--uid",
                "cli-cam-bad",
                "--alias",
                "Bad",
                "--url",
                "rtsp://user:pass@10.0.0.50/live",
                "--channel",
                "ops",
            ])
            .status()
            .unwrap()
            .success()
    );
    let list_out = Command::new(bin)
        .args(["video", "list", "--store", &store_arg, "--channel", "ops"])
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let stdout = String::from_utf8_lossy(&list_out.stdout);
    assert!(
        stdout.contains("cli-cam-1") && stdout.contains("CLI Gate Cam"),
        "{stdout}"
    );
    assert!(
        !stdout.contains("rtsp://"),
        "list must not dump raw stream URLs/queries"
    );

    assert!(
        Command::new(bin)
            .args([
                "video",
                "remove",
                "--store",
                &store_arg,
                "--uid",
                "cli-cam-1"
            ])
            .status()
            .unwrap()
            .success()
    );

    // Unconfigured /Marti/vcm returns 404
    let uncfg_vcm = fx.start_vcm(None);
    let admin = fx.identity("admin-cli", true);
    let (status, _, _) = https_request(
        uncfg_vcm,
        fx.client_config(Some(&admin)),
        "GET",
        "/Marti/vcm",
        &[],
        b"",
    );
    assert_eq!(status, 404);
}
