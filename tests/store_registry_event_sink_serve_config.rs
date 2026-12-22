//! Integration tests for RT-44: `StoreRegistry`, `EventSink`, and `server::serve(ServeConfig)`.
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
    channel, device,
    event_sink::{EventSink, EventSource},
    geofence::{self, AffiliationFilter, RuleInput, TriggerMode},
    history, https, listener,
    metrics::MetricsRegistry,
    mission::Missions,
    monitor::Monitor,
    relay::Broadcaster,
    server::{self, Limits, ServeConfig},
    store_registry::StoreRegistry,
    udp_ingest::UdpIngest,
};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    net::{TcpStream, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn make_ca() -> (Certificate, Issuer<'static, KeyPair>) {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let key = KeyPair::generate().unwrap();
    (params.self_signed(&key).unwrap(), Issuer::new(params, key))
}

fn make_leaf(issuer: &Issuer<'_, KeyPair>, server: bool) -> (Certificate, KeyPair) {
    let mut params = CertificateParams::new(vec!["localhost".into()]).unwrap();
    params.extended_key_usages = vec![if server {
        ExtendedKeyUsagePurpose::ServerAuth
    } else {
        ExtendedKeyUsagePurpose::ClientAuth
    }];
    let key = KeyPair::generate().unwrap();
    (params.signed_by(&key, issuer).unwrap(), key)
}

fn fresh_cot(uid: &str, callsign: &str, lat: f64, lon: f64) -> String {
    let now = OffsetDateTime::now_utc();
    let time_s = now.format(&Rfc3339).unwrap();
    let stale_s = (now + Duration::from_secs(120)).format(&Rfc3339).unwrap();
    format!(
        r#"<event version="2.0" uid="{uid}" type="a-f-G-U-C" time="{time_s}" start="{time_s}" stale="{stale_s}" how="m-g"><point lat="{lat}" lon="{lon}" hae="0" ce="10" le="10"/><detail><contact callsign="{callsign}"/></detail></event>"#
    )
}

fn create_assets(dir: &std::path::Path) -> std::path::PathBuf {
    let assets = dir.join("assets");
    fs::create_dir_all(assets.join("assets")).unwrap();
    fs::write(
        assets.join("index.html"),
        "<!doctype html><title>map</title>",
    )
    .unwrap();
    fs::write(assets.join("assets/app.js"), "console.log('ok')").unwrap();
    fs::write(assets.join("assets/app.css"), "body{}").unwrap();
    assets
}

fn client_tls(root: &Certificate, cert: &Certificate, key: &KeyPair) -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.add(root.der().clone()).unwrap();
    Arc::new(
        ClientConfig::builder_with_provider(listener::crypto_provider())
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

fn create_channel(store_path: &std::path::Path, name: &str) {
    let args: Vec<String> = vec![
        "create".into(),
        "--store".into(),
        store_path.to_str().unwrap().into(),
        "--name".into(),
        name.into(),
    ];
    channel::command(&args).unwrap();
}

fn grant_channel(store_path: &std::path::Path, name: &str, device_id: &str, mode: &str) {
    let args: Vec<String> = vec![
        "set".into(),
        "--store".into(),
        store_path.to_str().unwrap().into(),
        "--name".into(),
        name.into(),
        "--id".into(),
        device_id.into(),
        "--mode".into(),
        mode.into(),
    ];
    channel::command(&args).unwrap();
}

fn square_box() -> Vec<[f64; 2]> {
    vec![
        [35.0, -110.0],
        [35.0, -109.9],
        [35.1, -109.9],
        [35.1, -110.0],
    ]
}

#[test]
fn browser_map_open_fails_closed_without_device_store() {
    let dir = tempfile::tempdir().unwrap();
    let assets = create_assets(dir.path());
    let err = BrowserMap::open(StoreRegistry::default(), &assets, None, None)
        .err()
        .expect("BrowserMap::open must fail closed without devices store");
    assert!(err.to_string().contains("--device-store"), "{err}");
}

#[test]
fn event_sink_fans_out_mtls_udp_and_strictly_scoped_federation_peer() {
    let dir = tempfile::tempdir().unwrap();
    let assets = create_assets(dir.path());
    let (_root, issuer) = make_ca();

    let devices_path = dir.path().join("devices.sqlite");
    let devices = device::Store::init(&devices_path).unwrap();
    create_channel(&devices_path, "ops");
    create_channel(&devices_path, "secret");

    let register = |name: &str| {
        let (cert, _key) = make_leaf(&issuer, false);
        let path = dir.path().join(format!("{name}.pem"));
        fs::write(&path, cert.pem()).unwrap();
        let id = devices.create(&path).unwrap();
        (cert, id)
    };
    let (mtls_cert, mtls_id) = register("mtls");
    let (_udp_cert, udp_id) = register("udp");
    let (peer_cert, peer_id) = register("peer");
    let (viewer_cert, viewer_id) = register("viewer");

    grant_channel(&devices_path, "ops", &mtls_id, "send");
    grant_channel(&devices_path, "ops", &udp_id, "send");
    // Give the federation peer grants on BOTH channels so we can prove
    // EventSource::FederationPeer remains pinned strictly to "ops".
    grant_channel(&devices_path, "ops", &peer_id, "send");
    grant_channel(&devices_path, "secret", &peer_id, "send");
    grant_channel(&devices_path, "ops", &viewer_id, "receive");
    grant_channel(&devices_path, "secret", &viewer_id, "receive");

    let history_store =
        history::Store::open_or_init(&dir.path().join("history.sqlite"), Some(24)).unwrap();
    let geofence_store =
        Arc::new(geofence::Store::open_or_init(&dir.path().join("geofences.sqlite")).unwrap());
    let missions = Missions::init(devices.clone()).unwrap();

    geofence_store
        .create_rule(&RuleInput {
            name: "Ops Box".into(),
            channel: "ops".into(),
            trigger_mode: TriggerMode::Enter,
            affiliation: AffiliationFilter::All,
            vertices: square_box(),
            enabled: true,
            broadcast_cot: true,
        })
        .unwrap();
    geofence_store
        .create_rule(&RuleInput {
            name: "Secret Box".into(),
            channel: "secret".into(),
            trigger_mode: TriggerMode::Enter,
            affiliation: AffiliationFilter::All,
            vertices: square_box(),
            enabled: true,
            broadcast_cot: false,
        })
        .unwrap();

    let stores = StoreRegistry::from_devices(devices.clone())
        .with_history(Some(history_store.clone()))
        .with_geofences(Some(geofence_store.clone()))
        .with_missions(Some(missions));
    let map = Arc::new(BrowserMap::open(stores.clone(), &assets, None, None).unwrap());
    let sink = EventSink::new(stores.clone())
        .with_map(Some(map.clone()))
        .with_broadcaster(Some(Broadcaster::default()))
        .with_federation_scope(Some((peer_id.clone(), "ops".into())));

    // 1. mTLS client event: outside -> inside triggers Ops Box, updates map & history.
    let mtls_out = fresh_cot("UID-MTLS", "MTLS-1", 34.5, -110.5);
    let mtls_in = fresh_cot("UID-MTLS", "MTLS-1", 35.05, -109.95);
    sink.observe_leaf(
        EventSource::MtlsClient,
        mtls_cert.der().as_ref(),
        mtls_out.as_bytes(),
    );
    sink.observe_leaf(
        EventSource::MtlsClient,
        mtls_cert.der().as_ref(),
        mtls_in.as_bytes(),
    );

    // 2. UDP ingest event: outside -> inside triggers Ops Box, updates map & history.
    let udp_out = fresh_cot("UID-UDP", "UDP-1", 34.5, -110.5);
    let udp_in = fresh_cot("UID-UDP", "UDP-1", 35.05, -109.95);
    sink.observe_identity(EventSource::UdpIngest, &udp_id, udp_out.as_bytes());
    sink.observe_identity(EventSource::UdpIngest, &udp_id, udp_in.as_bytes());

    // 3. Federation peer event: triggers Ops Box ONLY (never Secret Box, never BrowserMap or history).
    let peer_out = fresh_cot("UID-PEER", "PEER-1", 34.5, -110.5);
    let peer_in = fresh_cot("UID-PEER", "PEER-1", 35.05, -109.95);
    sink.observe_leaf(
        EventSource::FederationPeer,
        peer_cert.der().as_ref(),
        peer_out.as_bytes(),
    );
    sink.observe_leaf(
        EventSource::FederationPeer,
        peer_cert.der().as_ref(),
        peer_in.as_bytes(),
    );

    // 4. Synthetic rt-geofence-* alert UID must never self-loop on any source.
    let synthetic_out = fresh_cot("rt-geofence-1-99", "ALERT", 34.5, -110.5);
    let synthetic_in = fresh_cot("rt-geofence-1-99", "ALERT", 35.05, -109.95);
    sink.observe_leaf(
        EventSource::MtlsClient,
        mtls_cert.der().as_ref(),
        synthetic_out.as_bytes(),
    );
    sink.observe_leaf(
        EventSource::MtlsClient,
        mtls_cert.der().as_ref(),
        synthetic_in.as_bytes(),
    );

    // Verify BrowserMap has UID-MTLS and UID-UDP (and NOT UID-PEER).
    let resp = map.handle(https::Request {
        method: "GET".into(),
        target: "/map/api/tracks".into(),
        headers: vec![],
        body: vec![],
        verified_client_leaf: Some(viewer_cert.der().to_vec()),
    });
    assert_eq!(resp.status, 200);
    let tracks_json: Value = serde_json::from_slice(&resp.body).unwrap();
    let uids: Vec<&str> = tracks_json["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["uid"].as_str())
        .collect();
    assert!(uids.contains(&"UID-MTLS"), "{uids:?}");
    assert!(uids.contains(&"UID-UDP"), "{uids:?}");
    assert!(
        !uids.contains(&"UID-PEER"),
        "federation peer events must not bypass scoping into BrowserMap: {uids:?}"
    );

    // Verify History recorded UID-MTLS and UID-UDP (2 points each) and NOT UID-PEER.
    let hist = history_store
        .query(&history::Query {
            channels: Some(vec!["ops".into(), "secret".into()]),
            uid: None,
            since_ms: None,
            until_ms: None,
            limit: 100,
        })
        .unwrap();
    assert!(hist.records.iter().any(|r| r.uid == "UID-MTLS"));
    assert!(hist.records.iter().any(|r| r.uid == "UID-UDP"));
    assert!(!hist.records.iter().any(|r| r.uid == "UID-PEER"));

    // Verify Geofence breaches: 3 on "ops" (MTLS, UDP, PEER), 0 on "secret", 0 for rt-geofence-*.
    let ops_breaches = geofence_store
        .list_breaches_for_channels(&["ops".into()], 100)
        .unwrap();
    let breach_uids: Vec<&str> = ops_breaches.iter().map(|b| b.uid.as_str()).collect();
    assert_eq!(ops_breaches.len(), 3, "{breach_uids:?}");
    assert!(breach_uids.contains(&"UID-MTLS"));
    assert!(breach_uids.contains(&"UID-UDP"));
    assert!(breach_uids.contains(&"UID-PEER"));
    assert!(!breach_uids.contains(&"rt-geofence-1-99"));

    let secret_breaches = geofence_store
        .list_breaches_for_channels(&["secret".into()], 100)
        .unwrap();
    assert!(
        secret_breaches.is_empty(),
        "federation peer must stay pinned to --federation-channel: {secret_breaches:?}"
    );

    // Verify MetricsRegistry renders exact Prometheus gauges through StoreRegistry.
    let metrics = MetricsRegistry {
        stores,
        ..Default::default()
    };
    let rendered = metrics.render_prometheus();
    assert!(rendered.contains("rusty_tak_store_configured{store=\"devices\"} 1\n"));
    assert!(rendered.contains("rusty_tak_store_items{store=\"devices\"} 4\n"));
    assert!(rendered.contains("rusty_tak_store_configured{store=\"geofences\"} 1\n"));
    assert!(rendered.contains("rusty_tak_store_items{store=\"geofences\"} 2\n"));
    assert!(rendered.contains("rusty_tak_store_configured{store=\"videos\"} 0\n"));
    assert!(rendered.contains("rusty_tak_store_items{store=\"videos\"} 0\n"));
}

#[test]
fn event_sink_federation_peer_fails_closed_without_matching_scope() {
    let dir = tempfile::tempdir().unwrap();
    let (_root, issuer) = make_ca();

    let devices_path = dir.path().join("devices.sqlite");
    let devices = device::Store::init(&devices_path).unwrap();
    create_channel(&devices_path, "ops");
    create_channel(&devices_path, "secret");

    let (peer_cert, _peer_key) = make_leaf(&issuer, false);
    let peer_pem = dir.path().join("peer.pem");
    fs::write(&peer_pem, peer_cert.pem()).unwrap();
    let peer_id = devices.create(&peer_pem).unwrap();

    grant_channel(&devices_path, "ops", &peer_id, "send");
    grant_channel(&devices_path, "secret", &peer_id, "send");

    let geofence_store =
        Arc::new(geofence::Store::open_or_init(&dir.path().join("geofences.sqlite")).unwrap());
    for (name, ch) in [("Ops Box", "ops"), ("Secret Box", "secret")] {
        geofence_store
            .create_rule(&RuleInput {
                name: name.into(),
                channel: ch.into(),
                trigger_mode: TriggerMode::Enter,
                affiliation: AffiliationFilter::All,
                vertices: square_box(),
                enabled: true,
                broadcast_cot: false,
            })
            .unwrap();
    }

    let stores = StoreRegistry::from_devices(devices).with_geofences(Some(geofence_store.clone()));

    // 1. Missing federation_scope (None) must fail closed and trigger zero breaches.
    let unscoped_sink = EventSink::new(stores.clone());
    let out_ev = fresh_cot("UID-UNSCOPED", "PEER-UNSCOPED", 34.5, -110.5);
    let in_ev = fresh_cot("UID-UNSCOPED", "PEER-UNSCOPED", 35.05, -109.95);
    unscoped_sink.observe_leaf(
        EventSource::FederationPeer,
        peer_cert.der().as_ref(),
        out_ev.as_bytes(),
    );
    unscoped_sink.observe_leaf(
        EventSource::FederationPeer,
        peer_cert.der().as_ref(),
        in_ev.as_bytes(),
    );
    unscoped_sink.observe_identity(EventSource::FederationPeer, &peer_id, out_ev.as_bytes());
    unscoped_sink.observe_identity(EventSource::FederationPeer, &peer_id, in_ev.as_bytes());

    // 2. Mismatched federation_scope (different peer_id) must also fail closed.
    let mismatched_sink =
        EventSink::new(stores).with_federation_scope(Some(("f".repeat(64), "ops".into())));
    let mm_out = fresh_cot("UID-MISMATCH", "PEER-MISMATCH", 34.5, -110.5);
    let mm_in = fresh_cot("UID-MISMATCH", "PEER-MISMATCH", 35.05, -109.95);
    mismatched_sink.observe_leaf(
        EventSource::FederationPeer,
        peer_cert.der().as_ref(),
        mm_out.as_bytes(),
    );
    mismatched_sink.observe_leaf(
        EventSource::FederationPeer,
        peer_cert.der().as_ref(),
        mm_in.as_bytes(),
    );

    let breaches = geofence_store
        .list_breaches_for_channels(&["ops".into(), "secret".into()], 100)
        .unwrap();
    assert!(
        breaches.is_empty(),
        "FederationPeer with missing or mismatched scope must fail closed: {breaches:?}"
    );
}

#[test]
fn serve_config_defaults_validation_and_end_to_end_event_sink_relay() {
    let dir = tempfile::tempdir().unwrap();
    let assets = create_assets(dir.path());
    let (root, issuer) = make_ca();
    let (server_cert, server_key) = make_leaf(&issuer, true);
    fs::write(dir.path().join("server.pem"), server_cert.pem()).unwrap();
    fs::write(dir.path().join("key.pem"), server_key.serialize_pem()).unwrap();
    fs::write(dir.path().join("ca.pem"), root.pem()).unwrap();

    // 1. Fail-closed validation: zero limits and UDP ingest without policy both error immediately.
    {
        let (l, tls) = listener::bind(
            "127.0.0.1:0".parse().unwrap(),
            &dir.path().join("server.pem"),
            &dir.path().join("key.pem"),
            &dir.path().join("ca.pem"),
        )
        .unwrap();
        let err = server::serve(
            ServeConfig::new(l, tls, Arc::new(AtomicBool::new(false))).with_limits(Limits {
                connections: 0,
                ..Default::default()
            }),
        )
        .unwrap_err();
        assert!(err.to_string().contains("nonzero"), "{err}");
    }
    {
        let (l, tls) = listener::bind(
            "127.0.0.1:0".parse().unwrap(),
            &dir.path().join("server.pem"),
            &dir.path().join("key.pem"),
            &dir.path().join("ca.pem"),
        )
        .unwrap();
        let udp = UdpIngest::bind("127.0.0.1:0".parse().unwrap(), "a".repeat(64)).unwrap();
        let err = server::serve(
            ServeConfig::new(l, tls, Arc::new(AtomicBool::new(false))).with_udp_ingest(Some(udp)),
        )
        .unwrap_err();
        assert!(err.to_string().contains("device policy"), "{err}");
    }

    // 2. Minimal ServeConfig::new defaults start ready and stop cleanly with no optional config.
    {
        let (l, tls) = listener::bind(
            "127.0.0.1:0".parse().unwrap(),
            &dir.path().join("server.pem"),
            &dir.path().join("key.pem"),
            &dir.path().join("ca.pem"),
        )
        .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let monitor = Monitor::default();
        let handle = thread::spawn({
            let stop = stop.clone();
            let monitor = monitor.clone();
            move || server::serve(ServeConfig::new(l, tls, stop).with_monitor(monitor))
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while !monitor.snapshot().ready && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(monitor.snapshot().ready);
        stop.store(true, Ordering::Release);
        handle.join().unwrap().unwrap();
        assert!(!monitor.snapshot().ready);
    }

    // 3. Full ServeConfig + StoreRegistry + EventSink: mTLS + UDP + geofence b-a-g CoT broadcast!
    let devices_path = dir.path().join("devices.sqlite");
    let devices = device::Store::init(&devices_path).unwrap();
    create_channel(&devices_path, "ops");

    let (sender_cert, sender_key) = make_leaf(&issuer, false);
    let sender_pem = dir.path().join("sender.pem");
    fs::write(&sender_pem, sender_cert.pem()).unwrap();
    let sender_id = devices.create(&sender_pem).unwrap();

    let (recv_cert, recv_key) = make_leaf(&issuer, false);
    let recv_pem = dir.path().join("recv.pem");
    fs::write(&recv_pem, recv_cert.pem()).unwrap();
    let recv_id = devices.create(&recv_pem).unwrap();

    let (udp_cert, _udp_key) = make_leaf(&issuer, false);
    let udp_pem = dir.path().join("udp.pem");
    fs::write(&udp_pem, udp_cert.pem()).unwrap();
    let udp_id = devices.create(&udp_pem).unwrap();

    grant_channel(&devices_path, "ops", &sender_id, "send");
    grant_channel(&devices_path, "ops", &udp_id, "send");
    grant_channel(&devices_path, "ops", &recv_id, "receive");

    let geofence_store =
        Arc::new(geofence::Store::open_or_init(&dir.path().join("geofences.sqlite")).unwrap());
    geofence_store
        .create_rule(&RuleInput {
            name: "Live Box".into(),
            channel: "ops".into(),
            trigger_mode: TriggerMode::Enter,
            affiliation: AffiliationFilter::All,
            vertices: square_box(),
            enabled: true,
            broadcast_cot: true,
        })
        .unwrap();

    let stores = StoreRegistry::from_devices(devices).with_geofences(Some(geofence_store));
    let map = Arc::new(BrowserMap::open(stores.clone(), &assets, None, None).unwrap());
    let broadcaster = Broadcaster::default();
    let sink = EventSink::new(stores.clone())
        .with_map(Some(map.clone()))
        .with_broadcaster(Some(broadcaster.clone()));

    let (cot_listener, cot_tls) = listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &dir.path().join("server.pem"),
        &dir.path().join("key.pem"),
        &dir.path().join("ca.pem"),
    )
    .unwrap();
    let cot_addr = cot_listener.local_addr().unwrap();
    let udp_ingest = UdpIngest::bind("127.0.0.1:0".parse().unwrap(), udp_id).unwrap();
    let udp_addr = udp_ingest.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let monitor = Monitor::default();

    let server_handle = thread::spawn({
        let stop = stop.clone();
        let monitor = monitor.clone();
        let stores = stores.clone();
        move || {
            server::serve(
                ServeConfig::new(cot_listener, cot_tls, stop)
                    .with_stores(&stores)
                    .with_monitor(monitor)
                    .with_udp_ingest(Some(udp_ingest))
                    .with_broadcaster(Some(broadcaster))
                    .with_event_sink(sink),
            )
        }
    });

    let deadline = Instant::now() + Duration::from_secs(3);
    while !monitor.snapshot().ready && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(monitor.snapshot().ready);

    // Connect receiver on "ops" so it receives the relayed CoT and the synthetic b-a-g alert.
    let recv_sock = TcpStream::connect(cot_addr).unwrap();
    recv_sock
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut recv_tls = StreamOwned::new(
        ClientConnection::new(
            client_tls(&root, &recv_cert, &recv_key),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap(),
        recv_sock,
    );
    // Heartbeat barrier ensures receiver is registered in the relay before publishing.
    let hb = r#"<event version="2.0" uid="recv-hb" type="t-x-c-t" time="2026-12-21T00:00:00Z" start="2026-12-21T00:00:00Z" stale="2026-12-21T01:00:00Z" how="m-g"><point lat="0" lon="0" hae="0" ce="1" le="1"/></event>"#;
    recv_tls.write_all(hb.as_bytes()).unwrap();
    recv_tls.flush().unwrap();
    let mut hb_buf = [0u8; 512];
    let n = recv_tls.read(&mut hb_buf).unwrap();
    assert!(
        std::str::from_utf8(&hb_buf[..n])
            .unwrap()
            .contains("recv-hb")
    );

    // Send outside then inside over mTLS -> triggers b-a-g geofence broadcast to receiver.
    let send_sock = TcpStream::connect(cot_addr).unwrap();
    let mut send_tls = StreamOwned::new(
        ClientConnection::new(
            client_tls(&root, &sender_cert, &sender_key),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap(),
        send_sock,
    );
    send_tls
        .write_all(fresh_cot("LIVE-1", "ALPHA", 34.5, -110.5).as_bytes())
        .unwrap();
    send_tls
        .write_all(fresh_cot("LIVE-1", "ALPHA", 35.05, -109.95).as_bytes())
        .unwrap();
    send_tls.flush().unwrap();

    // Send a UDP datagram as well to confirm EventSink handles both live sources simultaneously.
    let udp_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    udp_sock
        .send_to(
            fresh_cot("UDP-LIVE", "SENSOR", 34.8, -110.2).as_bytes(),
            udp_addr,
        )
        .unwrap();

    // Read relayed frames until we see both LIVE-1 and the synthetic rt-geofence-* b-a-g alert.
    let mut received = String::new();
    let read_deadline = Instant::now() + Duration::from_secs(4);
    let mut chunk = [0u8; 4096];
    while Instant::now() < read_deadline {
        if received.contains("LIVE-1")
            && received.contains("UDP-LIVE")
            && received.contains("type=\"b-a-g\"")
            && received.contains("rt-geofence-")
        {
            break;
        }
        match recv_tls.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => received.push_str(&String::from_utf8_lossy(&chunk[..n])),
            Err(_) => break,
        }
    }
    assert!(received.contains("LIVE-1"), "missing mTLS CoT: {received}");
    assert!(received.contains("UDP-LIVE"), "missing UDP CoT: {received}");
    assert!(
        received.contains("type=\"b-a-g\"") && received.contains("rt-geofence-"),
        "missing synthetic geofence b-a-g alert broadcast: {received}"
    );

    stop.store(true, Ordering::Release);
    drop(send_tls);
    drop(recv_tls);
    server_handle.join().unwrap().unwrap();
}
