use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, KeyUsagePurpose,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    process::Command,
    sync::Arc,
    thread,
    time::Duration,
};

fn ca() -> (Certificate, Issuer<'static, KeyPair>) {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let key = KeyPair::generate().unwrap();
    (params.self_signed(&key).unwrap(), Issuer::new(params, key))
}

fn leaf(issuer: &Issuer<'_, KeyPair>, server: bool, expired: bool) -> (Certificate, KeyPair) {
    let mut params = CertificateParams::new(vec!["localhost".into()]).unwrap();
    params.extended_key_usages = vec![if server {
        ExtendedKeyUsagePurpose::ServerAuth
    } else {
        ExtendedKeyUsagePurpose::ClientAuth
    }];
    if expired {
        params.not_before = time::OffsetDateTime::now_utc() - time::Duration::days(2);
        params.not_after = time::OffsetDateTime::now_utc() - time::Duration::days(1);
    }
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
        Self::named("rt-01-mtls-")
    }

    fn named(prefix: &str) -> Self {
        let dir = tempfile::Builder::new().prefix(prefix).tempdir().unwrap();
        if prefix.starts_with("rt28a-") {
            eprintln!("RT28a temporary_directory={}", dir.path().display());
        }
        let (root, issuer) = ca();
        let (cert, key) = leaf(&issuer, true, false);
        fs::write(dir.path().join("server.pem"), cert.pem()).unwrap();
        fs::write(dir.path().join("key.pem"), key.serialize_pem()).unwrap();
        fs::write(dir.path().join("ca.pem"), root.pem()).unwrap();
        Self { dir, root, issuer }
    }

    fn bind(&self) -> (std::net::TcpListener, Arc<rustls::ServerConfig>) {
        rusty_tak::listener::bind(
            "127.0.0.1:0".parse().unwrap(),
            &self.dir.path().join("server.pem"),
            &self.dir.path().join("key.pem"),
            &self.dir.path().join("ca.pem"),
        )
        .unwrap()
    }

    fn client(&self, identity: Option<&(Certificate, KeyPair)>) -> Arc<ClientConfig> {
        let mut roots = RootCertStore::empty();
        roots.add(self.root.der().clone()).unwrap();
        let builder = ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots);
        Arc::new(match identity {
            Some((cert, key)) => builder
                .with_client_auth_cert(
                    vec![cert.der().clone()],
                    PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
                )
                .unwrap(),
            None => builder.with_no_client_auth(),
        })
    }
}

// RT-28a uses the existing mTLS fixture and listener, with a separate temp root
// and OS-assigned loopback port. No QA credentials or device paths are used.
type EncodingClient = StreamOwned<ClientConnection, TcpStream>;
const ENCODING_XML: &[u8] = include_bytes!("fixtures/rt28a-event.xml");
const ENCODING_PB: &[u8] = include_bytes!("fixtures/rt28a-event.pb");

fn read_xml_frame(client: &mut EncodingClient) -> Vec<u8> {
    // Avoid losing read-ahead when a control response and first data coalesce.
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"</event>") {
        let mut byte = [0];
        client.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
        assert!(bytes.len() < 8192);
    }
    bytes
}

fn encoding_client(server: &BoundedServer, fixture: &Fixture) -> EncodingClient {
    let identity = leaf(&fixture.issuer, false, false);
    encoding_client_identity(server, fixture, &identity)
}

fn encoding_client_identity(
    server: &BoundedServer,
    fixture: &Fixture,
    identity: &(Certificate, KeyPair),
) -> EncodingClient {
    let socket = TcpStream::connect(server.address).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut client = StreamOwned::new(
        ClientConnection::new(
            fixture.client(Some(identity)),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap(),
        socket,
    );
    let announcement = read_xml_frame(&mut client);
    eprintln!(
        "RT28a announcement_xml={}",
        String::from_utf8_lossy(&announcement)
    );
    assert!(
        String::from_utf8(announcement)
            .unwrap()
            .contains("<TakProtocolSupport version=\"1\"/>")
    );
    client
}

fn encoding_request(version: &str) -> Vec<u8> {
    format!("<event type=\"t-x-takp-q\"><detail><TakControl><TakRequest version=\"{version}\"/></TakControl></detail></event>").into_bytes()
}

fn encoding_silent(client: &mut EncodingClient) {
    client
        .sock
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let error = client
        .read(&mut [0; 1])
        .expect_err("unexpected cross-session delivery");
    assert!(matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ));
    client
        .sock
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
}

#[test]
fn tak_v1_merge_directional_policy_and_session_heartbeats() {
    let fixture = Fixture::named("rt28a-merge-policy-");
    let path = fixture.dir.path().join("devices.db");
    let store = rusty_tak::device::Store::init(&path).unwrap();
    let identities = [
        leaf(&fixture.issuer, false, false),
        leaf(&fixture.issuer, false, false),
    ];
    let ids: Vec<_> = identities
        .iter()
        .enumerate()
        .map(|(i, identity)| {
            let cert = fixture.dir.path().join(format!("client-{i}.pem"));
            fs::write(&cert, identity.0.pem()).unwrap();
            store.create(&cert).unwrap()
        })
        .collect();
    let channel = |extra: &[&str]| {
        let mut args = vec![
            extra[0].to_owned(),
            "--store".into(),
            path.to_str().unwrap().into(),
            "--name".into(),
            "encoding".into(),
        ];
        args.extend(extra[1..].iter().map(|v| (*v).to_owned()));
        rusty_tak::channel::command(&args).unwrap();
    };
    channel(&["create"]);
    channel(&["set", "--id", &ids[0], "--mode", "send"]);
    channel(&["set", "--id", &ids[1], "--mode", "receive"]);
    let (listener, config) = fixture.bind();
    let server = BoundedServer::with_policy(
        listener,
        config,
        rusty_tak::server::Limits {
            tak_v1: true,
            ..Default::default()
        },
        Some(store),
    );
    let mut xml = encoding_client_identity(&server, &fixture, &identities[0]);
    let mut binary = encoding_client_identity(&server, &fixture, &identities[1]);
    negotiate(&mut binary, "1", true);
    encoding_send(&server, &mut xml, ENCODING_XML);
    let mut bytes = vec![0; ENCODING_PB.len()];
    binary.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, ENCODING_PB);
    // A receive-only binary sender cannot publish to the send-only XML peer.
    encoding_send(&server, &mut binary, ENCODING_PB);
    encoding_silent(&mut xml);
    channel(&["set", "--id", &ids[0], "--mode", "receive"]);
    channel(&["set", "--id", &ids[1], "--mode", "send"]);
    let normalized = encoding_send(&server, &mut binary, ENCODING_PB);
    assert_eq!(read_xml_frame(&mut xml), normalized);
    encoding_send(&server, &mut xml, ENCODING_XML);
    encoding_silent(&mut binary);
    // With all memberships removed, neither direction carries data, but both
    // authenticated sessions still receive their own heartbeat in their mode.
    for id in &ids {
        channel(&["set", "--id", id, "--mode", "none"]);
    }
    encoding_send(&server, &mut binary, ENCODING_PB);
    encoding_silent(&mut xml);
    encoding_send(&server, &mut xml, ENCODING_XML);
    encoding_silent(&mut binary);
    let heartbeat = String::from_utf8(ENCODING_XML.to_vec())
        .unwrap()
        .replace("a-f-G-U-C", "t-x-c-t");
    let heartbeat_pb = rusty_tak::encoding::to_protobuf(heartbeat.as_bytes(), 4096).unwrap();
    encoding_send(&server, &mut xml, heartbeat.as_bytes());
    assert_eq!(read_xml_frame(&mut xml), heartbeat.trim().as_bytes());
    encoding_silent(&mut binary);
    encoding_send(&server, &mut binary, &heartbeat_pb);
    let mut echo = vec![0; heartbeat_pb.len()];
    binary.read_exact(&mut echo).unwrap();
    assert_eq!(echo, heartbeat_pb);
    encoding_silent(&mut xml);
}

#[test]
fn tak_v1_merge_idle_and_control_only_frames_do_not_consume_completion_budget() {
    let fixture = Fixture::named("rt28a-merge-timing-");
    let server = BoundedServer::start(
        &fixture,
        rusty_tak::server::Limits {
            tak_v1: true,
            frame_timeout: Duration::from_millis(250),
            ..Default::default()
        },
    );
    let (mut sender, mut receiver) = encoding_pair(&server, &fixture);
    let mut binary = encoding_client(&server, &fixture);
    negotiate(&mut binary, "1", true);
    binary.write_all(&[0xbf, 2, 0x0a, 0]).unwrap(); // complete control-only message
    thread::sleep(Duration::from_millis(600));
    assert_eq!(server.monitor.snapshot().sessions, 3);
    encoding_send(&server, &mut sender, ENCODING_XML);
    assert_eq!(read_xml_frame(&mut receiver), ENCODING_XML.trim_ascii());
    let mut bytes = vec![0; ENCODING_PB.len()];
    binary.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, ENCODING_PB);
    // Frame timing begins at magic, including an incomplete length prefix.
    binary.write_all(&[0xbf, 0x80]).unwrap();
    assert_closed(binary.read(&mut [0; 1]));
    wait_snapshot(&server.monitor, |s| s.sessions == 2);
    encoding_send(&server, &mut sender, ENCODING_XML);
    assert_eq!(read_xml_frame(&mut receiver), ENCODING_XML.trim_ascii());
}

fn negotiate(client: &mut EncodingClient, version: &str, supported: bool) {
    client.write_all(&encoding_request(version)).unwrap();
    let response = String::from_utf8(read_xml_frame(client)).unwrap();
    eprintln!(
        "RT28a request_xml={} response_xml={response}",
        String::from_utf8_lossy(&encoding_request(version))
    );
    assert!(response.contains(&format!("<TakResponse status=\"{supported}\"/>")));
}

fn encoding_send(server: &BoundedServer, sender: &mut EncodingClient, bytes: &[u8]) -> Vec<u8> {
    sender.write_all(bytes).unwrap();
    server.events.recv_timeout(Duration::from_secs(3)).unwrap()
}

fn encoding_pair(server: &BoundedServer, fixture: &Fixture) -> (EncodingClient, EncodingClient) {
    let mut receiver = encoding_client(server, fixture);
    encoding_send(server, &mut receiver, ENCODING_XML);
    let mut sender = encoding_client(server, fixture);
    encoding_send(server, &mut sender, ENCODING_XML);
    assert_eq!(read_xml_frame(&mut receiver), ENCODING_XML.trim_ascii());
    (sender, receiver)
}

#[test]
fn tak_v1_tls_negotiates_mixed_recipients_and_keeps_no_request_xml() {
    let fixture = Fixture::named("rt28a-encoding-");
    let server = BoundedServer::start(
        &fixture,
        rusty_tak::server::Limits {
            tak_v1: true,
            ..Default::default()
        },
    );
    eprintln!(
        "RT28a mixed encoding listener={} identity=fresh-distinct-mTLS permissions=CA-only broadcast",
        server.address
    );
    let (mut sender, mut xml) = encoding_pair(&server, &fixture);
    let mut binary = encoding_client(&server, &fixture);
    negotiate(&mut binary, "99", false);
    // Unsupported version retains XML delivery and permits a subsequent request.
    encoding_send(&server, &mut sender, ENCODING_XML);
    assert_eq!(read_xml_frame(&mut xml), ENCODING_XML.trim_ascii());
    assert_eq!(read_xml_frame(&mut binary), ENCODING_XML.trim_ascii());
    negotiate(&mut binary, "1", true);
    // An XML frame lacking required TAK fields reaches XML peers unchanged,
    // drops only the binary delivery, and leaves the binary session usable.
    encoding_send(&server, &mut sender, b"<event><detail/></event>");
    assert_eq!(read_xml_frame(&mut xml), b"<event><detail/></event>");
    encoding_send(&server, &mut sender, ENCODING_XML);
    assert_eq!(read_xml_frame(&mut xml), ENCODING_XML.trim_ascii());
    let mut actual = vec![0; ENCODING_PB.len()];
    binary.read_exact(&mut actual).unwrap();
    assert_eq!(actual, ENCODING_PB);

    // Split inbound binary frame, then concatenated frames, reaches both XML peers.
    for chunk in ENCODING_PB.chunks(7) {
        binary.write_all(chunk).unwrap();
    }
    let normalized = server.events.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(read_xml_frame(&mut sender), normalized);
    assert_eq!(read_xml_frame(&mut xml), normalized);
    binary.write_all(&ENCODING_PB.repeat(2)).unwrap();
    for _ in 0..2 {
        assert_eq!(
            server.events.recv_timeout(Duration::from_secs(3)).unwrap(),
            normalized
        );
        assert_eq!(read_xml_frame(&mut sender), normalized);
        assert_eq!(read_xml_frame(&mut xml), normalized);
    }
    assert!(
        String::from_utf8(normalized)
            .unwrap()
            .contains("<unfamiliar version=\"42\"><nested value=\"a&amp;b\"/></unfamiliar>")
    );
    assert!(
        server.events.try_recv().is_err(),
        "control requests must not relay"
    );
}

#[test]
fn tak_v1_tls_coalesced_switch_failures_and_disconnect_isolate_other_clients() {
    let fixture = Fixture::named("rt28a-failures-");
    let server = BoundedServer::start(
        &fixture,
        rusty_tak::server::Limits {
            tak_v1: true,
            frame_bytes: 4096,
            ..Default::default()
        },
    );
    eprintln!("RT28a failure listener={} max_payload=4096", server.address);
    let (mut sender, mut receiver) = encoding_pair(&server, &fixture);
    let mut coalesced = encoding_client(&server, &fixture);
    coalesced
        .write_all(&[encoding_request("1"), ENCODING_PB.to_vec()].concat())
        .unwrap();
    assert!(
        String::from_utf8(read_xml_frame(&mut coalesced))
            .unwrap()
            .contains("status=\"true\"")
    );
    let event = server.events.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(read_xml_frame(&mut sender), event);
    assert_eq!(read_xml_frame(&mut receiver), event);
    drop(coalesced);
    wait_snapshot(&server.monitor, |s| s.sessions == 2);
    for bytes in [
        vec![0],
        vec![0xbf, 0],
        vec![0xbf, 1, 0xff],
        vec![0xbf, 0x81, 0x20],
        vec![0xbf, 0xff, 0xff, 0xff, 0xff, 0x10],
    ] {
        let mut bad = encoding_client(&server, &fixture);
        negotiate(&mut bad, "1", true);
        bad.write_all(&bytes).unwrap();
        assert_closed(bad.read(&mut [0; 1]));
        wait_snapshot(&server.monitor, |s| s.sessions == 2);
        encoding_send(&server, &mut sender, ENCODING_XML);
        assert_eq!(read_xml_frame(&mut receiver), ENCODING_XML.trim_ascii());
    }
    for bytes in [encoding_request("1")[..25].to_vec(), encoding_request("1")] {
        let mut disconnected = encoding_client(&server, &fixture);
        disconnected.write_all(&bytes).unwrap();
        drop(disconnected);
        wait_snapshot(&server.monitor, |s| s.sessions == 2);
        encoding_send(&server, &mut sender, ENCODING_XML);
        assert_eq!(read_xml_frame(&mut receiver), ENCODING_XML.trim_ascii());
    }
}

#[test]
fn tak_v1_tls_truncated_body_times_out_without_stalling_healthy_pair() {
    let fixture = Fixture::named("rt28a-timeout-");
    let server = BoundedServer::start(
        &fixture,
        rusty_tak::server::Limits {
            tak_v1: true,
            frame_timeout: Duration::from_millis(800),
            ..Default::default()
        },
    );
    eprintln!(
        "RT28a timeout listener={} frame_timeout_ms=800",
        server.address
    );
    let (mut sender, mut receiver) = encoding_pair(&server, &fixture);
    let mut bad = encoding_client(&server, &fixture);
    negotiate(&mut bad, "1", true);
    bad.write_all(&ENCODING_PB[..10]).unwrap();
    for _ in 0..12 {
        encoding_send(&server, &mut sender, ENCODING_XML);
        read_xml_frame(&mut receiver);
        encoding_send(&server, &mut receiver, ENCODING_XML);
        read_xml_frame(&mut sender);
        thread::sleep(Duration::from_millis(100));
    }
    wait_snapshot(&server.monitor, |s| s.sessions == 2);
    // Bad peer may have queued outbound data; session count proves timeout closure.
    encoding_send(&server, &mut sender, ENCODING_XML);
    assert_eq!(read_xml_frame(&mut receiver), ENCODING_XML.trim_ascii());
}

#[test]
fn tak_v1_managed_admission_precedes_announcement_and_revocation_closes_session() {
    let fixture = Fixture::named("rt28a-managed-");
    let store = rusty_tak::device::Store::init(&fixture.dir.path().join("devices.db")).unwrap();
    let allowed = leaf(&fixture.issuer, false, false);
    let denied = leaf(&fixture.issuer, false, false);
    let cert_path = fixture.dir.path().join("allowed.pem");
    fs::write(&cert_path, allowed.0.pem()).unwrap();
    let id = store.create(&cert_path).unwrap();
    let (listener, config) = fixture.bind();
    let address = listener.local_addr().unwrap();
    eprintln!(
        "RT28a managed listener={address} identities=fresh-distinct permissions=one-enabled-one-unregistered"
    );
    let server_store = store.clone();
    let server = thread::spawn(move || {
        let channel = rusty_tak::relay::Channel::default();
        for _ in 0..2 {
            let (socket, _) = listener.accept().unwrap();
            let _ = channel.receive_with_limits(
                socket,
                config.clone(),
                Some(&server_store),
                &rusty_tak::server::Limits {
                    tak_v1: true,
                    ..Default::default()
                },
                |_, _| panic!("control must not become event"),
            );
        }
    });
    let connect = |identity| {
        let socket = TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        StreamOwned::new(
            ClientConnection::new(
                fixture.client(Some(identity)),
                ServerName::try_from("localhost").unwrap(),
            )
            .unwrap(),
            socket,
        )
    };
    let mut client = connect(&allowed);
    assert!(
        String::from_utf8(read_xml_frame(&mut client))
            .unwrap()
            .contains("TakProtocolSupport")
    );
    negotiate(&mut client, "1", true);
    store.disable(&id).unwrap();
    assert_closed(client.read(&mut [0; 1]));
    let mut client = connect(&denied);
    assert_closed(client.read(&mut [0; 1]));
    server.join().unwrap();
}

fn submit(
    address: std::net::SocketAddr,
    config: Arc<ClientConfig>,
    event: &[u8],
) -> std::io::Result<()> {
    let socket = TcpStream::connect(address)?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;
    let connection =
        ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap();
    let mut stream = StreamOwned::new(connection, socket);
    // Split the frame across application writes; also exercise concatenated events.
    stream.write_all(&event[..event.len() / 2])?;
    stream.write_all(&event[event.len() / 2..])?;
    stream.flush()?;
    stream.conn.send_close_notify();
    stream.flush()?;
    // TLS 1.3 can report rejection only after the client's final handshake write.
    let _ = stream.read(&mut [0]);
    Ok(())
}

#[test]
fn authenticates_two_identities_and_rejects_bad_clients_before_handling() {
    let fixture = Fixture::new();
    let first = leaf(&fixture.issuer, false, false);
    let second = leaf(&fixture.issuer, false, false);
    let expired = leaf(&fixture.issuer, false, true);
    let (_, foreign_ca) = ca();
    let foreign = leaf(&foreign_ca, false, false);
    let (listener, config) = fixture.bind();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut outcomes = Vec::new();
        for _ in 0..6 {
            let (socket, _) = listener.accept().unwrap();
            let mut events = Vec::new();
            let result = rusty_tak::listener::receive(socket, config.clone(), |identity, event| {
                events.push((identity.to_vec(), event))
            });
            outcomes.push((result, events));
        }
        outcomes
    });
    let event = b"<event uid=\"synthetic\"><detail><unknown/></detail></event>";
    for identity in [
        Some(&first),
        None,
        Some(&expired),
        Some(&foreign),
        Some(&second),
    ] {
        let _ = submit(address, fixture.client(identity), &event.repeat(2));
    }
    let oversized = [
        b"<event>".as_slice(),
        &vec![b'x'; rusty_tak::MAX_EVENT_BYTES],
        b"</event>",
    ]
    .concat();
    let _ = submit(address, fixture.client(Some(&first)), &oversized);
    let outcomes = server.join().unwrap();
    for index in [1, 2, 3, 5] {
        assert!(outcomes[index].0.is_err(), "session {index} should fail");
        assert!(
            outcomes[index].1.is_empty(),
            "rejected input reached handler"
        );
    }
    for (index, identity) in [(0, &first), (4, &second)] {
        assert!(outcomes[index].0.is_ok(), "{:?}", outcomes[index].0);
        assert_eq!(
            outcomes[index].1,
            vec![(identity.0.der().to_vec(), event.to_vec()); 2]
        );
    }
    assert_ne!(first.0.der(), second.0.der());
}

#[test]
fn executable_rejects_invalid_configuration_with_context() {
    let fixture = Fixture::new();
    let run = |bind: &str, cert: &str, key: &str, ca: &str| {
        Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args([
                "--bind",
                bind,
                "--cert",
                cert,
                "--key",
                key,
                "--client-ca",
                ca,
            ])
            .current_dir(fixture.dir.path())
            .output()
            .unwrap()
    };
    let (_, wrong_key) = leaf(&fixture.issuer, true, false);
    fs::write(
        fixture.dir.path().join("wrong.pem"),
        wrong_key.serialize_pem(),
    )
    .unwrap();
    fs::write(fixture.dir.path().join("empty.pem"), "").unwrap();
    for (bind, cert, key, ca, expected) in [
        ("bad", "server.pem", "key.pem", "ca.pem", "invalid --bind"),
        ("0.0.0.0:0", "server.pem", "key.pem", "ca.pem", "loopback"),
        (
            "127.0.0.1:0",
            "missing.pem",
            "key.pem",
            "ca.pem",
            "missing.pem",
        ),
        (
            "127.0.0.1:0",
            "server.pem",
            "empty.pem",
            "ca.pem",
            "no supported PEM key",
        ),
        (
            "127.0.0.1:0",
            "server.pem",
            "wrong.pem",
            "ca.pem",
            "certificate/private key",
        ),
        (
            "127.0.0.1:0",
            "server.pem",
            "key.pem",
            "empty.pem",
            "no PEM certificates",
        ),
    ] {
        let output = run(bind, cert, key, ca);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{:?}",
            output
        );
    }
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let output = run(
        &occupied.local_addr().unwrap().to_string(),
        "server.pem",
        "key.pem",
        "ca.pem",
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("bind 127.0.0.1:"));
    let output = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing required option --bind"));
}

#[test]
fn executable_keeps_accepting_after_a_rejected_client() {
    use std::io::BufRead;
    use std::process::Stdio;
    struct Running(std::process::Child);
    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let fixture = Fixture::new();
    let mut server = Running(
        Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args([
                "--bind",
                "127.0.0.1:0",
                "--cert",
                "server.pem",
                "--key",
                "key.pem",
                "--client-ca",
                "ca.pem",
            ])
            .current_dir(fixture.dir.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let output = server.0.stdout.take().unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    thread::spawn(move || {
        for line in std::io::BufReader::new(output).lines() {
            if sender.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let ready = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    let address = ready
        .strip_prefix("Listening on ")
        .unwrap()
        .parse()
        .unwrap();
    let _ = submit(address, fixture.client(None), b"<event/>");
    for _ in 0..2 {
        let identity = leaf(&fixture.issuer, false, false);
        submit(address, fixture.client(Some(&identity)), b"<event/>").unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
            "Accepted CoT event (8 bytes)"
        );
    }
    assert!(server.0.try_wait().unwrap().is_none());
}

#[test]
fn executable_relays_original_frames_in_order_and_reconnects_without_replay() {
    use std::io::BufRead;
    use std::process::Stdio;
    struct Running(std::process::Child);
    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let fixture = Fixture::new();
    let mut server = Running(
        Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args([
                "--bind",
                "127.0.0.1:22089",
                "--cert",
                "server.pem",
                "--key",
                "key.pem",
                "--client-ca",
                "ca.pem",
            ])
            .current_dir(fixture.dir.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let output = server.0.stdout.take().unwrap();
    let (send, logs) = std::sync::mpsc::channel();
    thread::spawn(move || {
        for line in std::io::BufReader::new(output).lines() {
            if send.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    assert_eq!(
        logs.recv_timeout(Duration::from_secs(5)).unwrap(),
        "Listening on 127.0.0.1:22089"
    );
    let first = leaf(&fixture.issuer, false, false);
    let second = leaf(&fixture.issuer, false, false);
    let connect = |identity| {
        let socket = TcpStream::connect("127.0.0.1:22089").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        StreamOwned::new(
            ClientConnection::new(
                fixture.client(Some(identity)),
                ServerName::try_from("localhost").unwrap(),
            )
            .unwrap(),
            socket,
        )
    };
    let accepted = |size| {
        assert_eq!(
            logs.recv_timeout(Duration::from_secs(5)).unwrap(),
            format!("Accepted CoT event ({size} bytes)")
        );
    };
    let receive = |stream: &mut StreamOwned<ClientConnection, TcpStream>, expected: &[u8]| {
        let mut actual = vec![0; expected.len()];
        stream.read_exact(&mut actual).unwrap();
        assert_eq!(actual, expected);
    };
    let no_event = |stream: &mut StreamOwned<ClientConnection, TcpStream>| {
        stream
            .sock
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        let error = stream
            .read(&mut [0; 1])
            .expect_err("unexpected echo, duplicate, or replay");
        assert!(matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ));
        stream
            .sock
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
    };
    // An accepted readiness event is a server-side membership barrier, avoiding
    // races between completing the client handshake and joining the channel.
    let ready = b"<event uid='ready'/>";
    let mut recipient = connect(&second);
    recipient.write_all(ready).unwrap();
    recipient.flush().unwrap();
    accepted(ready.len());
    // Rejected clients cannot publish into a channel with an active recipient.
    let _ = submit(
        "127.0.0.1:22089".parse().unwrap(),
        fixture.client(None),
        b"<event uid='unauthenticated'/>",
    );
    no_event(&mut recipient);
    let mut sender = connect(&first);
    let event = br#"<?xml version="1.0"?><event version="2.0" uid="TEST-001" type="a-f-G-U-C" time="2026-12-09T00:00:00Z" start="2026-12-09T00:00:00Z" stale="2026-12-09T01:00:00Z" how="m-g"><point lat="33.4484" lon="-112.0740" hae="0" ce="10" le="10"/><detail><contact callsign="SYNTHETIC"/><unknown value='a &amp; b'><nested><![CDATA[unchanged <bytes>]]></nested></unknown></detail></event>"#;
    let split = event.len() / 2;
    sender.write_all(&event[..split]).unwrap();
    sender.flush().unwrap();
    // No complete frame may be published until the second half arrives.
    no_event(&mut recipient);
    sender.write_all(&event[split..]).unwrap();
    sender.flush().unwrap();
    accepted(event.len());
    receive(&mut recipient, event);
    no_event(&mut sender);
    let next = b"<event uid='TEST-001'><detail><unknown order='second'/></detail></event>";
    sender
        .write_all(&[event.as_slice(), next].concat())
        .unwrap();
    sender.flush().unwrap();
    accepted(event.len());
    accepted(next.len());
    receive(&mut recipient, event);
    receive(&mut recipient, next);
    recipient.sock.shutdown(std::net::Shutdown::Both).unwrap();
    drop(recipient);
    // The sender survives a recipient's abrupt disconnect. This event must not
    // be replayed to the new session, even when it reuses a certificate.
    sender.write_all(b"<event uid='offline'/>").unwrap();
    sender.flush().unwrap();
    accepted(22);
    let mut recipient = connect(&second);
    recipient.write_all(ready).unwrap();
    recipient.flush().unwrap();
    accepted(ready.len());
    receive(&mut sender, ready);
    no_event(&mut recipient);
    let fresh = b"<event uid='TEST-001'><detail><unknown fresh='once'/></detail></event>";
    sender.write_all(fresh).unwrap();
    sender.flush().unwrap();
    accepted(fresh.len());
    receive(&mut recipient, fresh);
    no_event(&mut recipient);
    // Another session with the sender's certificate is still a recipient;
    // certificate identity and per-connection echo suppression are distinct.
    let mut same_identity = connect(&first);
    same_identity.write_all(ready).unwrap();
    same_identity.flush().unwrap();
    accepted(ready.len());
    receive(&mut sender, ready);
    receive(&mut recipient, ready);
    sender.write_all(fresh).unwrap();
    sender.flush().unwrap();
    accepted(fresh.len());
    receive(&mut recipient, fresh);
    receive(&mut same_identity, fresh);
    no_event(&mut sender);
    assert!(server.0.try_wait().unwrap().is_none());
}

struct BoundedServer {
    monitor: rusty_tak::monitor::Monitor,
    address: std::net::SocketAddr,
    stop: Arc<std::sync::atomic::AtomicBool>,
    worker: Option<thread::JoinHandle<std::io::Result<()>>>,
    events: std::sync::mpsc::Receiver<Vec<u8>>,
}

fn wait_snapshot(
    monitor: &rusty_tak::monitor::Monitor,
    predicate: impl Fn(rusty_tak::monitor::Snapshot) -> bool,
) -> rusty_tak::monitor::Snapshot {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = monitor.snapshot();
        if predicate(snapshot) {
            return snapshot;
        }
        assert!(std::time::Instant::now() < deadline, "{snapshot}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn monitoring_reconciles_connections_rejections_and_disconnects() {
    let fixture = Fixture::new();
    let server = BoundedServer::start(
        &fixture,
        rusty_tak::server::Limits {
            connections: 1,
            handshake_timeout: Duration::from_millis(300),
            ..Default::default()
        },
    );
    let initial = server.monitor.snapshot();
    assert!(initial.ready);
    assert_eq!(initial.accepted, 0);
    let client = server.connect(&fixture);
    let counts = server.monitor.snapshot();
    assert_eq!(
        (counts.connections, counts.sessions, counts.accepted),
        (1, 1, 1)
    );
    let mut excess = TcpStream::connect(server.address).unwrap();
    excess
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    assert_closed(excess.read(&mut [0]));
    assert_eq!(server.monitor.snapshot().capacity_rejected, 1);
    drop(client);
    wait_snapshot(&server.monitor, |s| s.closed == 1);
    let _ = submit(server.address, fixture.client(None), b"<event/>");
    wait_snapshot(&server.monitor, |s| s.closed == 2);
    let _stalled = TcpStream::connect(server.address).unwrap();
    let counts = wait_snapshot(&server.monitor, |s| s.closed == 3);
    assert_eq!(counts.authentication_rejected, 2);
    assert_eq!((counts.connections, counts.sessions), (0, 0));
    assert_eq!(counts.accepted, counts.closed);
    assert!(counts.ready);
    let monitor = server.monitor.clone();
    drop(server);
    assert!(!monitor.snapshot().ready);
}

#[test]
fn monitoring_counts_managed_admission_denial() {
    let fixture = Fixture::new();
    let store = rusty_tak::device::Store::init(&fixture.dir.path().join("devices.db")).unwrap();
    let (listener, config) = fixture.bind();
    let address = listener.local_addr().unwrap();
    let monitor = rusty_tak::monitor::Monitor::default();
    let monitoring = monitor.clone();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopping = stop.clone();
    let server = thread::spawn(move || {
        rusty_tak::server::serve(
            rusty_tak::server::ServeConfig::new(listener, config, stopping)
                .with_policy(Some(store))
                .with_monitor(monitoring)
                .with_on_event(|_, _| panic!("unauthorized event")),
        )
    });
    wait_snapshot(&monitor, |s| s.ready);
    let identity = leaf(&fixture.issuer, false, false);
    let _ = submit(address, fixture.client(Some(&identity)), b"<event/>");
    let counts = wait_snapshot(&monitor, |s| s.closed == 1);
    assert_eq!(counts.authorization_rejected, 1);
    assert_eq!(counts.authentication_rejected, 0);
    assert_eq!(counts.sessions, 0);
    stop.store(true, std::sync::atomic::Ordering::Release);
    server.join().unwrap().unwrap();
    assert!(!monitor.snapshot().ready);
}

#[cfg(unix)]
#[test]
fn executable_emits_private_monitoring_and_gracefully_stops() {
    use std::{io::BufRead, process::Stdio};
    struct Running(std::process::Child);
    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let fixture = Fixture::new();
    let mut server = Running(
        Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args([
                "--bind",
                "127.0.0.1:0",
                "--cert",
                "server.pem",
                "--key",
                "key.pem",
                "--client-ca",
                "ca.pem",
            ])
            .current_dir(fixture.dir.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut stdout = std::io::BufReader::new(server.0.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let address = line
        .trim()
        .strip_prefix("Listening on ")
        .unwrap()
        .parse()
        .unwrap();
    let stderr = server.0.stderr.take().unwrap();
    let (send, logs) = std::sync::mpsc::channel();
    let reader = thread::spawn(move || {
        for line in std::io::BufReader::new(stderr).lines() {
            send.send(line.unwrap()).unwrap();
        }
    });
    let mut captured = Vec::new();
    loop {
        let line = logs.recv_timeout(Duration::from_secs(5)).unwrap();
        let ready = line.starts_with("monitor_v1 ready=true");
        captured.push(line);
        if ready {
            break;
        }
    }
    let identity = leaf(&fixture.issuer, false, false);
    let _ = submit(
        address,
        fixture.client(Some(&identity)),
        b"<event uid='PRIVATE-DEVICE'><point lat='12.345' lon='67.890'/></event>",
    );
    line.clear();
    stdout.read_line(&mut line).unwrap();
    assert!(line.starts_with("Accepted CoT event"));
    // Observe a periodic snapshot as well as the startup snapshot.
    loop {
        let line = logs.recv_timeout(Duration::from_secs(5)).unwrap();
        let periodic = line.starts_with("monitor_v1 ready=true") && line.contains("closed=1 ");
        captured.push(line);
        if periodic {
            break;
        }
    }
    assert!(
        Command::new("kill")
            .args(["-TERM", &server.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    reader.join().unwrap();
    captured.extend(logs.try_iter());
    let monitoring: Vec<_> = captured
        .iter()
        .filter(|s| s.starts_with("monitor_v1 "))
        .collect();
    let last = monitoring.last().unwrap();
    assert!(last.contains("ready=false"));
    assert!(last.contains("connections=0 sessions=0 accepted=1 closed=1"));
    let allowed = [
        "ready",
        "connection_limit",
        "connections",
        "sessions",
        "accepted",
        "closed",
        "capacity_rejected",
        "authentication_rejected",
        "authorization_rejected",
        "deliveries",
        "delivered",
        "dropped",
        "pending",
    ];
    for line in monitoring {
        let fields: Vec<_> = line.split_whitespace().skip(1).collect();
        assert_eq!(fields.len(), allowed.len());
        for (field, expected) in fields.iter().zip(allowed) {
            let (key, value) = field.split_once('=').unwrap();
            assert_eq!(key, expected);
            if key == "ready" {
                assert!(["true", "false"].contains(&value));
            } else {
                value.parse::<u64>().unwrap();
            }
        }
        for private in [
            "PRIVATE-DEVICE",
            "12.345",
            "67.890",
            &rusty_tak::device::identity(identity.0.der()),
        ] {
            assert!(!line.contains(private));
        }
    }
    assert!(
        captured
            .iter()
            .any(|s| s.starts_with("audit_v1 ") && s.contains("event=session outcome=closed"))
    );
}

fn assert_closed(result: std::io::Result<usize>) {
    match result {
        Ok(0) => (),
        Err(error)
            if !matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) => {}
        other => panic!("expected closed connection, got {other:?}"),
    }
}

impl BoundedServer {
    fn start(fixture: &Fixture, limits: rusty_tak::server::Limits) -> Self {
        let (listener, config) = fixture.bind();
        Self::on_listener(listener, config, limits)
    }

    fn on_listener(
        listener: std::net::TcpListener,
        config: Arc<rustls::ServerConfig>,
        limits: rusty_tak::server::Limits,
    ) -> Self {
        Self::with_policy(listener, config, limits, None)
    }

    fn with_policy(
        listener: std::net::TcpListener,
        config: Arc<rustls::ServerConfig>,
        limits: rusty_tak::server::Limits,
        policy: Option<rusty_tak::device::Store>,
    ) -> Self {
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = stop.clone();
        let (send, events) = std::sync::mpsc::channel();
        let monitor = rusty_tak::monitor::Monitor::default();
        let monitoring = monitor.clone();
        let worker = thread::spawn(move || {
            rusty_tak::server::serve(
                rusty_tak::server::ServeConfig::new(listener, config, stopping)
                    .with_policy(policy)
                    .with_limits(limits)
                    .with_monitor(monitoring)
                    .with_on_event(move |_, event| {
                        send.send(event.to_vec()).unwrap();
                    }),
            )
        });
        wait_snapshot(&monitor, |s| s.ready);
        Self {
            monitor,
            address,
            stop,
            worker: Some(worker),
            events,
        }
    }

    fn connect(&self, fixture: &Fixture) -> StreamOwned<ClientConnection, TcpStream> {
        let identity = leaf(&fixture.issuer, false, false);
        let socket = TcpStream::connect(self.address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut client = StreamOwned::new(
            ClientConnection::new(
                fixture.client(Some(&identity)),
                ServerName::try_from("localhost").unwrap(),
            )
            .unwrap(),
            socket,
        );
        client.write_all(b"<event/>").unwrap();
        client.flush().unwrap();
        assert_eq!(
            self.events.recv_timeout(Duration::from_secs(3)).unwrap(),
            b"<event/>"
        );
        client
    }

    fn exchange(
        &self,
        sender: &mut StreamOwned<ClientConnection, TcpStream>,
        recipient: &mut StreamOwned<ClientConnection, TcpStream>,
        event: &[u8],
    ) {
        sender.write_all(event).unwrap();
        sender.flush().unwrap();
        assert_eq!(
            self.events.recv_timeout(Duration::from_secs(3)).unwrap(),
            event
        );
        let mut actual = vec![0; event.len()];
        recipient.read_exact(&mut actual).unwrap();
        assert_eq!(actual, event);
    }
}

impl Drop for BoundedServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        self.worker.take().unwrap().join().unwrap().unwrap();
    }
}

#[test]
fn bounded_sessions_release_handshake_and_frame_slots_without_interrupting_relay() {
    let fixture = Fixture::new();
    let limits = rusty_tak::server::Limits {
        connections: 3,
        handshake_timeout: Duration::from_millis(150),
        frame_timeout: Duration::from_secs(2),
        frame_bytes: 128,
        recipient_queue: 2,
        ..Default::default()
    };
    let server = BoundedServer::start(&fixture, limits);
    let mut recipient = server.connect(&fixture);
    let mut sender = server.connect(&fixture);
    let mut ready = [0; 8];
    recipient.read_exact(&mut ready).unwrap();
    let mut stalled = TcpStream::connect(server.address).unwrap();
    thread::sleep(Duration::from_millis(40));
    let mut excess = TcpStream::connect(server.address).unwrap();
    excess
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    assert_closed(excess.read(&mut [0]));
    server.exchange(
        &mut sender,
        &mut recipient,
        b"<event uid='during-handshake'/>",
    );
    stalled
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    assert_eq!(stalled.read(&mut [0]).unwrap(), 0);
    thread::sleep(Duration::from_millis(30));
    let mut oversized = server.connect(&fixture);
    sender.read_exact(&mut ready).unwrap();
    recipient.read_exact(&mut ready).unwrap();
    oversized
        .write_all(&[b"<event>".as_slice(), &[b'x'; 128]].concat())
        .unwrap();
    oversized.flush().unwrap();
    assert_closed(oversized.read(&mut [0]));
    server.exchange(
        &mut sender,
        &mut recipient,
        b"<event uid='after-oversized'/>",
    );
    thread::sleep(Duration::from_millis(30));
    let mut replacement = server.connect(&fixture);
    sender.read_exact(&mut ready).unwrap();
    recipient.read_exact(&mut ready).unwrap();
    server.exchange(
        &mut replacement,
        &mut recipient,
        b"<event uid='reused-slot'/>",
    );
}

#[test]
fn slow_recipient_queue_disconnects_and_shutdown_releases_address() {
    let began = std::time::Instant::now();
    let fixture = Fixture::new();
    let limits = rusty_tak::server::Limits {
        connections: 3,
        frame_bytes: 256 * 1024,
        recipient_queue: 2,
        frame_timeout: Duration::from_secs(60),
        write_timeout: Duration::from_secs(60),
        ..Default::default()
    };
    let server = BoundedServer::start(&fixture, limits.clone());
    let address = server.address;
    let mut slow = server.connect(&fixture);
    let mut recipient = server.connect(&fixture);
    let mut sender = server.connect(&fixture);
    let mut ready = [0; 8];
    recipient.read_exact(&mut ready).unwrap();
    let event = [
        b"<event><detail>".as_slice(),
        &vec![b'x'; 250 * 1024],
        b"</detail></event>",
    ]
    .concat();
    // Read the healthy recipient after every publication. The slow recipient
    // never reads until after its socket and two-entry queue have saturated.
    for _ in 0..100 {
        server.exchange(&mut sender, &mut recipient, &event);
    }
    let mut drained = Vec::new();
    let result = slow.read_to_end(&mut drained);
    assert!(
        result.is_ok()
            || result.as_ref().is_err_and(|e| !matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ))
    );
    assert!(drained.len() < event.len() * 100);
    assert!(server.monitor.snapshot().dropped > 0);
    wait_snapshot(&server.monitor, |s| s.sessions == 2 && s.connections == 2);
    assert!(
        began.elapsed() < Duration::from_secs(15),
        "queue overflow must precede the 60-second read/write deadlines"
    );
    thread::sleep(Duration::from_millis(30));
    let _replacement = server.connect(&fixture);
    recipient.read_exact(&mut ready).unwrap();
    server.exchange(&mut sender, &mut recipient, b"<event uid='after-slow'/>");
    let start = std::time::Instant::now();
    let monitor = server.monitor.clone();
    drop(server);
    let counts = monitor.snapshot();
    assert!(!counts.ready);
    assert_eq!(
        (counts.connections, counts.sessions, counts.pending),
        (0, 0, 0)
    );
    assert_eq!(counts.accepted, counts.closed);
    assert_eq!(counts.deliveries, counts.delivered + counts.dropped);
    assert!(start.elapsed() < Duration::from_secs(2));
    let (_, config) = fixture.bind();
    let listener = std::net::TcpListener::bind(address).unwrap();
    let restarted = BoundedServer::on_listener(listener, config, limits);
    let mut recipient = restarted.connect(&fixture);
    let mut sender = restarted.connect(&fixture);
    recipient.read_exact(&mut ready).unwrap();
    restarted.exchange(&mut sender, &mut recipient, b"<event uid='after-restart'/>");
    // Include a stalled handshake in graceful shutdown.
    let _handshake = TcpStream::connect(address).unwrap();
    thread::sleep(Duration::from_millis(30));
    drop(restarted);
}

#[test]
fn idle_authenticated_recipient_survives_frame_timeout_and_receives_fresh_event() {
    let fixture = Fixture::new();
    let server = BoundedServer::start(
        &fixture,
        rusty_tak::server::Limits {
            frame_timeout: Duration::from_millis(300),
            ..Default::default()
        },
    );
    let mut recipient = server.connect(&fixture);
    thread::sleep(Duration::from_millis(700));
    recipient.write_all(b" \n\t").unwrap();
    recipient.flush().unwrap();
    thread::sleep(Duration::from_millis(700));
    let mut sender = server.connect(&fixture);
    let mut ready = [0; 8];
    recipient
        .read_exact(&mut ready)
        .expect("idle recipient disconnected");
    server.exchange(
        &mut sender,
        &mut recipient,
        b"<event uid='fresh-after-idle'/>",
    );
    assert_eq!(server.monitor.snapshot().closed, 0);
}

#[test]
fn authenticated_heartbeat_reply_is_session_local_and_preserves_relay() {
    let fixture = Fixture::new();
    let server = BoundedServer::start(
        &fixture,
        rusty_tak::server::Limits {
            frame_timeout: Duration::from_millis(300),
            ..Default::default()
        },
    );
    let mut client = server.connect(&fixture);
    let mut observer = server.connect(&fixture);
    client.read_exact(&mut [0; 8]).unwrap();
    thread::sleep(Duration::from_millis(700));
    let ping = br#"<?xml version="1.0"?><event uid="rt06a-ping" type="t-x-c-t"><point lat="0" lon="0"/><detail/></event>"#;
    client.write_all(&ping[..30]).unwrap();
    client.flush().unwrap();
    thread::sleep(Duration::from_millis(50));
    client.write_all(&ping[30..]).unwrap();
    client.flush().unwrap();
    assert_eq!(
        server.events.recv_timeout(Duration::from_secs(3)).unwrap(),
        ping
    );
    let mut reply = vec![0; ping.len()];
    client
        .read_exact(&mut reply)
        .expect("missing session heartbeat reply");
    assert_eq!(reply, ping);
    observer
        .sock
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let error = observer
        .read(&mut [0])
        .expect_err("heartbeat leaked to another session");
    assert!(matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ));
    observer
        .sock
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    server.exchange(
        &mut client,
        &mut observer,
        b"<event type='a-f-G-U-C'><detail><event type='t-x-c-t'/></detail></event>",
    );
    assert_eq!(server.monitor.snapshot().closed, 0);
}

#[test]
fn buffered_partial_frame_expires_after_idle_and_releases_slot() {
    let fixture = Fixture::new();
    let server = BoundedServer::start(
        &fixture,
        rusty_tak::server::Limits {
            connections: 1,
            frame_timeout: Duration::from_millis(300),
            ..Default::default()
        },
    );
    for prefix in [b"<".as_slice(), b"<?xml version='1.0'?>", b"<!--prefix-->"] {
        let mut client = server.connect(&fixture);
        thread::sleep(Duration::from_millis(700));
        // One application write supplies a complete frame plus the next prefix.
        // The parser can read ahead; the next frame must still get a deadline.
        client
            .write_all(&[b"<event/>".as_slice(), prefix].concat())
            .unwrap();
        client.flush().unwrap();
        assert_eq!(
            server.events.recv_timeout(Duration::from_secs(3)).unwrap(),
            b"<event/>"
        );
        assert_closed(client.read(&mut [0]));
        wait_snapshot(&server.monitor, |s| s.connections == 0 && s.sessions == 0);
    }
    let _replacement = server.connect(&fixture);
}

#[test]
fn incomplete_frame_trickle_cannot_extend_deadline() {
    let fixture = Fixture::new();
    let server = BoundedServer::start(
        &fixture,
        rusty_tak::server::Limits {
            connections: 3,
            frame_timeout: Duration::from_millis(300),
            frame_bytes: 128,
            recipient_queue: 2,
            ..Default::default()
        },
    );
    let mut recipient = server.connect(&fixture);
    let mut sender = server.connect(&fixture);
    let mut ready = [0; 8];
    recipient.read_exact(&mut ready).unwrap();
    let mut trickle = server.connect(&fixture);
    recipient.read_exact(&mut ready).unwrap();
    sender.read_exact(&mut ready).unwrap();
    trickle.write_all(b"<event>").unwrap();
    trickle.flush().unwrap();
    for _ in 0..8 {
        thread::sleep(Duration::from_millis(50));
        let _ = trickle.write_all(b"x").and_then(|()| trickle.flush());
        server.exchange(&mut sender, &mut recipient, b"<event/>");
        server.exchange(&mut recipient, &mut sender, b"<event/>");
    }
    let mut bytes = Vec::new();
    let result = trickle.read_to_end(&mut bytes);
    assert_closed(result.map(|_| 0));
    let _replacement = server.connect(&fixture);
}
