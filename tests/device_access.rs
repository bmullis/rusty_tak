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
        let dir = tempfile::Builder::new()
            .prefix("rt-08-device-")
            .tempdir_in(
                std::env::var_os("DEVICE_TEST_TMPDIR").map_or_else(std::env::temp_dir, Into::into),
            )
            .unwrap();
        let (root, issuer) = ca();
        let (cert, key) = leaf(&issuer, true, false);
        fs::write(dir.path().join("server.pem"), cert.pem()).unwrap();
        fs::write(dir.path().join("key.pem"), key.serialize_pem()).unwrap();
        fs::write(dir.path().join("ca.pem"), root.pem()).unwrap();
        Self { dir, root, issuer }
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

struct Server {
    child: std::process::Child,
    output: std::sync::mpsc::Receiver<String>,
    address: std::net::SocketAddr,
}
impl Server {
    fn start(fixture: &Fixture) -> Self {
        use std::{io::BufRead, process::Stdio};
        let mut child = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args([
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
            ])
            .current_dir(fixture.dir.path())
            .stdout(Stdio::piped())
            .stderr(fs::File::create(fixture.dir.path().join("audit.log")).unwrap())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, output) = std::sync::mpsc::channel();
        thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines() {
                if sender.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        let ready = output.recv_timeout(Duration::from_secs(5)).unwrap();
        let address = ready
            .strip_prefix("Listening on ")
            .unwrap()
            .parse()
            .unwrap();
        Self {
            child,
            output,
            address,
        }
    }
    fn connect(
        &self,
        fixture: &Fixture,
        identity: &(Certificate, KeyPair),
    ) -> StreamOwned<ClientConnection, TcpStream> {
        let socket = TcpStream::connect(self.address).unwrap();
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
    }
    fn accepted(&self) {
        assert_eq!(
            self.output.recv_timeout(Duration::from_secs(3)).unwrap(),
            "Accepted CoT event (21 bytes)"
        );
    }
    fn ready(&self, stream: &mut StreamOwned<ClientConnection, TcpStream>) {
        // A session-open audit is emitted before relay registration. A local
        // heartbeat echo proves registration and the session writer are ready,
        // even for receive-only sessions or identities without channel grants.
        let heartbeat = b"<event type=\"t-x-c-t\" uid=\"ready\"/>";
        stream.write_all(heartbeat).unwrap();
        stream.flush().unwrap();
        let mut reply = vec![0; heartbeat.len()];
        stream.read_exact(&mut reply).unwrap();
        assert_eq!(reply, heartbeat);
        // Consume this control frame's notification before data-frame checks.
        assert_eq!(
            self.output.recv_timeout(Duration::from_secs(3)).unwrap(),
            format!("Accepted CoT event ({} bytes)", heartbeat.len())
        );
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn admin(fixture: &Fixture, action: &str, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .args(["device", action, "--store", "devices.sqlite"])
        .args(extra)
        .current_dir(fixture.dir.path())
        .output()
        .unwrap()
}
fn successful(output: std::process::Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn channel_admin(fixture: &Fixture, action: &str, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .args(["channel", action, "--store", "devices.sqlite"])
        .args(extra)
        .current_dir(fixture.dir.path())
        .output()
        .unwrap()
}

#[test]
fn federation_channel_scope_cannot_fall_back_to_another_common_channel() {
    let fixture = Fixture::new();
    successful(admin(&fixture, "init", &[]));
    let store = rusty_tak::device::Store::open(&fixture.dir.path().join("devices.sqlite")).unwrap();
    let mut ids = Vec::new();
    for name in ["sender", "peer"] {
        let identity = leaf(&fixture.issuer, false, false);
        let path = fixture.dir.path().join(format!("{name}.pem"));
        fs::write(&path, identity.0.pem()).unwrap();
        ids.push(store.create(&path).unwrap());
    }
    for channel in ["selected", "other"] {
        successful(channel_admin(&fixture, "create", &["--name", channel]));
        for id in &ids {
            successful(channel_admin(
                &fixture,
                "set",
                &["--name", channel, "--id", id, "--mode", "both"],
            ));
        }
    }
    assert!(
        store
            .can_relay_on(&ids[0], &ids[1], Some("selected"))
            .unwrap()
    );
    successful(channel_admin(
        &fixture,
        "set",
        &["--name", "selected", "--id", &ids[1], "--mode", "send"],
    ));
    assert!(store.can_relay(&ids[0], &ids[1]).unwrap());
    assert!(
        !store
            .can_relay_on(&ids[0], &ids[1], Some("selected"))
            .unwrap()
    );
    assert!(
        store
            .can_relay_on(&ids[1], &ids[0], Some("selected"))
            .unwrap()
    );
    assert!(
        !store
            .can_relay_on(&ids[0], &ids[1], Some("absent"))
            .unwrap()
    );
    store.disable(&ids[1]).unwrap();
    assert!(
        !store
            .can_relay_on(&ids[1], &ids[0], Some("selected"))
            .unwrap()
    );
}

#[test]
fn channel_migration_is_explicit_and_failed_updates_preserve_policy() {
    let fixture = Fixture::new();
    let path = fixture.dir.path().join("devices.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE devices (id TEXT PRIMARY KEY, enabled INTEGER NOT NULL CHECK(enabled IN (0,1))); PRAGMA user_version = 1;").unwrap();
    let identity = leaf(&fixture.issuer, false, false);
    let id = rusty_tak::device::identity(identity.0.der());
    db.execute("INSERT INTO devices VALUES (?1, 1)", [&id])
        .unwrap();
    assert!(rusty_tak::device::Store::open(&path).is_err());
    successful(admin(&fixture, "init", &[]));
    let store = rusty_tak::device::Store::open(&path).unwrap();
    store.authorize(&id).unwrap();
    assert!(!store.can_relay(&id, &id).unwrap());
    successful(channel_admin(&fixture, "create", &["--name", "alpha"]));
    successful(channel_admin(
        &fixture,
        "set",
        &["--name", "alpha", "--id", &id, "--mode", "both"],
    ));
    assert!(store.can_relay(&id, &id).unwrap());
    db.execute_batch("CREATE TRIGGER fail_membership BEFORE UPDATE ON memberships BEGIN SELECT RAISE(ABORT, 'synthetic write failure'); END;").unwrap();
    assert!(
        !channel_admin(
            &fixture,
            "set",
            &["--name", "alpha", "--id", &id, "--mode", "send"]
        )
        .status
        .success()
    );
    assert!(store.can_relay(&id, &id).unwrap());
    db.execute_batch("DROP TRIGGER fail_membership;").unwrap();
    successful(admin(&fixture, "init", &[]));
    assert!(store.can_relay(&id, &id).unwrap());
    successful(admin(&fixture, "disable", &["--id", &id]));
    assert!(!store.can_relay(&id, &id).unwrap());
    successful(channel_admin(
        &fixture,
        "set",
        &["--name", "alpha", "--id", &id, "--mode", "none"],
    ));
    db.execute_batch("DROP TABLE memberships;").unwrap();
    assert!(store.can_relay(&id, &id).is_err());
}

#[test]
fn directional_channels_persist_and_live_changes_cover_duplicate_sessions() {
    let fixture = Fixture::new();
    successful(admin(&fixture, "init", &[]));
    for name in ["alpha", "beta"] {
        successful(channel_admin(&fixture, "create", &["--name", name]));
    }
    let identities: Vec<_> = (0..4)
        .map(|_| leaf(&fixture.issuer, false, false))
        .collect();
    let mut ids = Vec::new();
    for (i, identity) in identities.iter().enumerate() {
        let name = format!("client-{i}.pem");
        fs::write(fixture.dir.path().join(&name), identity.0.pem()).unwrap();
        ids.push(
            successful(admin(&fixture, "create", &["--cert", &name]))
                .trim()
                .to_owned(),
        );
    }
    let set = |i: usize, name: &str, mode: &str| {
        successful(channel_admin(
            &fixture,
            "set",
            &["--name", name, "--id", &ids[i], "--mode", mode],
        ));
    };
    set(0, "alpha", "send");
    set(1, "alpha", "receive");
    set(2, "alpha", "both");
    set(3, "beta", "both");
    let persisted = successful(channel_admin(&fixture, "list", &[]));
    let event = b"<event uid=\"shared\"/>";
    for restart in 0..3 {
        let server = Server::start(&fixture);
        let mut streams: Vec<_> = identities
            .iter()
            .chain([&identities[0], &identities[1]])
            .map(|identity| server.connect(&fixture, identity))
            .collect();
        // Confirm every session is registered before publishing to any of them.
        for stream in &mut streams {
            server.ready(stream);
        }
        let owners = [0, 1, 2, 3, 0, 1];
        let verify = |streams: &mut Vec<StreamOwned<ClientConnection, TcpStream>>,
                      removed: bool| {
            for sender in 0..streams.len() {
                streams[sender].write_all(event).unwrap();
                streams[sender].flush().unwrap();
                assert_eq!(
                    server.output.recv_timeout(Duration::from_secs(3)).unwrap_or_else(|error| {
                        panic!("sender {sender}, restart {restart}, removed {removed}: {error}\n{}",
                            fs::read_to_string(fixture.dir.path().join("audit.log")).unwrap())
                    }),
                    "Accepted CoT event (21 bytes)"
                );
                for recipient in 0..streams.len() {
                    let allowed = sender != recipient
                        && matches!(owners[sender], 0 | 2)
                        && matches!(owners[recipient], 1 | 2)
                        && !(removed && (owners[sender] == 0 || owners[recipient] == 1));
                    streams[recipient]
                        .sock
                        .set_read_timeout(Some(Duration::from_millis(if allowed {
                            3000
                        } else {
                            100
                        })))
                        .unwrap();
                    if allowed {
                        let mut got = [0; 21];
                        streams[recipient].read_exact(&mut got).unwrap();
                        assert_eq!(&got, event);
                    } else {
                        let error = streams[recipient].read(&mut [0; 1]).unwrap_err();
                        assert!(matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ));
                    }
                }
            }
        };
        verify(&mut streams, restart == 2);
        if restart < 2 {
            assert_eq!(persisted, successful(channel_admin(&fixture, "list", &[])));
        }
        if restart == 1 {
            set(0, "alpha", "none");
            set(1, "alpha", "none");
            verify(&mut streams, true);
            // Session control remains available after channel membership removal.
            let heartbeat = b"<event type=\"t-x-c-t\" uid=\"heartbeat\"/>";
            streams[0].write_all(heartbeat).unwrap();
            streams[0]
                .sock
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reply = vec![0; heartbeat.len()];
            streams[0].read_exact(&mut reply).unwrap();
            assert_eq!(&reply, heartbeat);
            assert!(
                server
                    .output
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap()
                    .contains("Accepted CoT event")
            );

            // A fresh duplicate does not recover removed access.
            let mut duplicate = server.connect(&fixture, &identities[0]);
            server.ready(&mut duplicate);
            duplicate.write_all(event).unwrap();
            duplicate.flush().unwrap();
            server.accepted();
            assert!(streams[2].read(&mut [0; 1]).is_err());
        }
    }
    let before = successful(channel_admin(&fixture, "list", &[]));
    successful(admin(&fixture, "disable", &["--id", &ids[0]]));
    assert!(
        !channel_admin(
            &fixture,
            "set",
            &["--name", "alpha", "--id", &ids[0], "--mode", "both"]
        )
        .status
        .success()
    );
    assert!(
        !channel_admin(
            &fixture,
            "set",
            &["--name", "absent", "--id", &ids[2], "--mode", "both"]
        )
        .status
        .success()
    );
    assert!(
        !channel_admin(
            &fixture,
            "set",
            &["--name", "alpha", "--id", &ids[2], "--mode", "invalid"]
        )
        .status
        .success()
    );
    assert_eq!(before, successful(channel_admin(&fixture, "list", &[])));
}
fn closed(stream: &mut StreamOwned<ClientConnection, TcpStream>) {
    match stream.read(&mut [0; 1]) {
        Ok(0) => (),
        Err(e) => assert!(
            !matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
            "session remained open: {e}"
        ),
        other => panic!("expected closed access: {other:?}"),
    }
}

#[test]
fn operator_commands_persist_distinct_devices_and_revoke_live_access() {
    let fixture = Fixture::new();
    let first = leaf(&fixture.issuer, false, false);
    let second = leaf(&fixture.issuer, false, false);
    let unknown = leaf(&fixture.issuer, false, false);
    fs::write(fixture.dir.path().join("first.pem"), first.0.pem()).unwrap();
    fs::write(fixture.dir.path().join("second.pem"), second.0.pem()).unwrap();
    successful(admin(&fixture, "init", &[]));
    let first_id = successful(admin(&fixture, "create", &["--cert", "first.pem"]));
    let second_id = successful(admin(&fixture, "create", &["--cert", "second.pem"]));
    successful(channel_admin(&fixture, "create", &["--name", "local"]));
    for id in [&first_id, &second_id] {
        successful(channel_admin(
            &fixture,
            "set",
            &["--name", "local", "--id", id.trim(), "--mode", "both"],
        ));
    }
    assert_ne!(first_id, second_id);
    assert_eq!(first_id.trim(), rusty_tak::device::identity(first.0.der()));
    let before = successful(admin(&fixture, "list", &[]));
    assert_eq!(before.lines().count(), 2);
    assert!(before.lines().all(|line| line.ends_with("enabled")));
    assert!(
        !admin(&fixture, "create", &["--cert", "missing.pem"])
            .status
            .success()
    );
    assert!(
        !admin(&fixture, "disable", &["--id", "unknown"])
            .status
            .success()
    );
    successful(admin(&fixture, "init", &[]));
    assert_eq!(before, successful(admin(&fixture, "list", &[])));
    // Force a storage-layer failure through the real operator command.
    let db = rusqlite::Connection::open(fixture.dir.path().join("devices.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_disable BEFORE UPDATE ON devices BEGIN SELECT RAISE(ABORT, 'synthetic write failure'); END;").unwrap();
    assert!(
        !admin(&fixture, "disable", &["--id", first_id.trim()])
            .status
            .success()
    );
    assert_eq!(before, successful(admin(&fixture, "list", &[])));
    db.execute_batch("DROP TRIGGER fail_disable;").unwrap();
    let event = b"<event uid=\"shared\"/>";
    let server = Server::start(&fixture);
    for identity in [&first, &second] {
        let mut stream = server.connect(&fixture, identity);
        stream.write_all(event).unwrap();
        stream.flush().unwrap();
        server.accepted();
    }
    drop(server);
    let server = Server::start(&fixture);
    let mut first_stream = server.connect(&fixture, &first);
    let mut second_stream = server.connect(&fixture, &second);
    first_stream.write_all(event).unwrap();
    server.accepted();
    second_stream.write_all(event).unwrap();
    server.accepted();
    let mut relayed = [0; 21];
    first_stream.read_exact(&mut relayed).unwrap();
    assert_eq!(&relayed, event);
    // Revocation must interrupt a partial frame, without waiting for another event.
    first_stream.write_all(b"<event").unwrap();
    successful(admin(&fixture, "disable", &["--id", first_id.trim()]));
    closed(&mut first_stream);
    successful(admin(&fixture, "disable", &["--id", first_id.trim()]));
    successful(admin(&fixture, "create", &["--cert", "first.pem"]));
    let after = successful(admin(&fixture, "list", &[]));
    assert!(after.contains(&format!("{} disabled", first_id.trim())));
    assert!(after.contains(&format!("{} enabled", second_id.trim())));
    for identity in [&first, &unknown] {
        let mut stream = server.connect(&fixture, identity);
        let _ = stream.write_all(event);
        closed(&mut stream);
    }
    second_stream.write_all(event).unwrap();
    server.accepted();
    assert!(
        server
            .output
            .recv_timeout(Duration::from_millis(300))
            .is_err()
    );
    drop(server);
    let server = Server::start(&fixture);
    let mut stream = server.connect(&fixture, &first);
    let _ = stream.write_all(event);
    closed(&mut stream);
    let mut trusted = server.connect(&fixture, &second);
    trusted.write_all(event).unwrap();
    trusted.flush().unwrap();
    server.accepted();
}

#[test]
fn store_failure_closes_idle_access_and_startup_never_creates_a_store() {
    let fixture = Fixture::new();
    let path = fixture.dir.path().join("devices.sqlite");
    assert!(rusty_tak::device::Store::open(&path).is_err());
    assert!(!path.exists());
    successful(admin(&fixture, "init", &[]));
    let first = leaf(&fixture.issuer, false, false);
    fs::write(fixture.dir.path().join("first.pem"), first.0.pem()).unwrap();
    successful(admin(&fixture, "create", &["--cert", "first.pem"]));
    let server = Server::start(&fixture);
    let mut stream = server.connect(&fixture, &first);
    stream.write_all(b"<event uid=\"shared\"/>").unwrap();
    server.accepted();
    fs::remove_file(path).unwrap();
    closed(&mut stream);
}

#[test]
fn audit_correlates_commands_sessions_and_rejections_without_payloads() {
    let fixture = Fixture::new();
    let first = leaf(&fixture.issuer, false, false);
    let expired = leaf(&fixture.issuer, false, true);
    fs::write(fixture.dir.path().join("first.pem"), first.0.pem()).unwrap();
    let init = admin(&fixture, "init", &[]);
    assert!(init.status.success());
    let create = admin(&fixture, "create", &["--cert", "first.pem"]);
    assert!(create.status.success());
    let id = String::from_utf8(create.stdout).unwrap().trim().to_owned();
    let server = Server::start(&fixture);
    let mut stream = server.connect(&fixture, &first);
    let secret = "synthetic-token-do-not-log";
    let event = format!(
        "<event uid=\"{secret}\"><point lat=\"34.123456789\" lon=\"-111.987654321\"/><detail><token>{secret}</token></detail></event>"
    );
    stream.write_all(event.as_bytes()).unwrap();
    assert!(
        server
            .output
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .starts_with("Accepted CoT event")
    );
    let mut rejected = server.connect(&fixture, &expired);
    let _ = rejected.write_all(event.as_bytes());
    closed(&mut rejected);
    let disable = admin(&fixture, "disable", &["--id", &id]);
    assert!(disable.status.success());
    closed(&mut stream);
    let mut disabled = server.connect(&fixture, &first);
    let _ = disabled.write_all(event.as_bytes());
    closed(&mut disabled);
    // Wait for the session's audit guard after observing socket shutdown.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let logs = loop {
        let logs = fs::read_to_string(fixture.dir.path().join("audit.log")).unwrap();
        if logs.contains("event=session outcome=closed")
            && logs.contains("event=authorization outcome=rejected")
        {
            break logs;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "missing session close audit"
        );
        thread::sleep(Duration::from_millis(10));
    };
    let all = format!(
        "{logs}{}{}{}",
        String::from_utf8(init.stderr).unwrap(),
        String::from_utf8(create.stderr).unwrap(),
        String::from_utf8(disable.stderr).unwrap()
    );
    for event in [
        "configuration outcome=applied",
        "device_store outcome=initialized",
        "device_create outcome=enabled",
        "device_disable outcome=disabled",
        "authentication outcome=rejected",
        "authorization outcome=rejected",
        "access outcome=revoked_or_store_unavailable",
    ] {
        assert!(all.contains(event), "missing {event}");
    }
    let authenticated = logs
        .lines()
        .find(|line| line.contains("event=authentication outcome=success"))
        .unwrap();
    assert!(authenticated.contains(&format!("identity={id}")));
    let session = authenticated.split("session=").nth(1).unwrap();
    let rejection = logs
        .lines()
        .find(|line| line.contains("event=authentication outcome=rejected"))
        .unwrap();
    assert!(rejection.contains("identity=unknown"));
    assert_ne!(rejection.split("session=").nth(1).unwrap(), session);
    for outcome in ["opened", "closed"] {
        assert!(logs.lines().any(
            |line| line.contains(&format!("event=session outcome={outcome}"))
                && line.ends_with(session)
                && line.contains(&id)
        ));
    }
    for line in all.lines().filter(|line| line.starts_with("audit_v1")) {
        let time = line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .strip_prefix("timestamp_ms=")
            .unwrap()
            .parse::<u128>()
            .unwrap();
        assert!(time > 0);
    }
    for forbidden in [
        secret,
        "34.123456789",
        "-111.987654321",
        "<event",
        "PRIVATE KEY",
        "CERTIFICATE",
    ] {
        assert!(!all.contains(forbidden), "sensitive fixture content leaked");
    }
    assert!(!all.contains(&first.1.serialize_pem()));
}

#[test]
fn bounded_listener_joins_policy_sessions_on_shutdown() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let fixture = Fixture::new();
    let identity = leaf(&fixture.issuer, false, false);
    let cert = fixture.dir.path().join("client.pem");
    fs::write(&cert, identity.0.pem()).unwrap();
    let store = rusty_tak::device::Store::init(&fixture.dir.path().join("devices.sqlite")).unwrap();
    store.create(&cert).unwrap();
    let (listener, config) = rusty_tak::listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &fixture.dir.path().join("server.pem"),
        &fixture.dir.path().join("key.pem"),
        &fixture.dir.path().join("ca.pem"),
    )
    .unwrap();
    let address = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let (send, received) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        rusty_tak::server::serve(
            rusty_tak::server::ServeConfig::new(listener, config, stopping)
                .with_policy(Some(store))
                .with_limits(rusty_tak::server::Limits {
                    connections: 2,
                    recipient_queue: 1,
                    frame_bytes: 128,
                    ..Default::default()
                })
                .with_on_event(move |_, event| {
                    send.send(event.to_vec()).unwrap();
                }),
        )
    });
    let socket = TcpStream::connect(address).unwrap();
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
        received.recv_timeout(Duration::from_secs(3)).unwrap(),
        b"<event/>"
    );
    // Leave a watched session blocked inside an incomplete frame and a second
    // session blocked in TLS authentication when requesting shutdown.
    client.write_all(b"<event").unwrap();
    client.flush().unwrap();
    let _handshake = TcpStream::connect(address).unwrap();
    thread::sleep(Duration::from_millis(30));
    let began = std::time::Instant::now();
    stop.store(true, Ordering::Release);
    worker.join().unwrap().unwrap();
    assert!(began.elapsed() < Duration::from_secs(2));
    closed(&mut client);
    let _rebound = std::net::TcpListener::bind(address).unwrap();
}
