//! Integration tests for RT-32 opt-in `--health-bind` readiness probe and
//! `--allow-non-loopback-bind` container networking flag.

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
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

struct Fixture {
    dir: tempfile::TempDir,
    root: Certificate,
    client: (Certificate, KeyPair),
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("rt32-health-bind-")
            .tempdir()
            .unwrap();
        let mut ca_params = CertificateParams::default();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let ca_key = KeyPair::generate().unwrap();
        let root = ca_params.self_signed(&ca_key).unwrap();
        let issuer = Issuer::new(ca_params, ca_key);

        let issue = |server: bool| {
            let mut params = CertificateParams::new(vec!["localhost".into()]).unwrap();
            params.extended_key_usages = vec![if server {
                ExtendedKeyUsagePurpose::ServerAuth
            } else {
                ExtendedKeyUsagePurpose::ClientAuth
            }];
            let key = KeyPair::generate().unwrap();
            (params.signed_by(&key, &issuer).unwrap(), key)
        };

        let (server_cert, server_key) = issue(true);
        let client = issue(false);
        fs::write(dir.path().join("ca.pem"), root.pem()).unwrap();
        fs::write(dir.path().join("server.pem"), server_cert.pem()).unwrap();
        fs::write(dir.path().join("server.key"), server_key.serialize_pem()).unwrap();
        fs::write(dir.path().join("client.pem"), client.0.pem()).unwrap();
        Self { dir, root, client }
    }

    fn tls_client_config(&self) -> Arc<ClientConfig> {
        let mut roots = RootCertStore::empty();
        roots.add(self.root.der().clone()).unwrap();
        Arc::new(
            ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_client_auth_cert(
                    vec![self.client.0.der().clone()],
                    PrivatePkcs8KeyDer::from(self.client.1.serialize_der()).into(),
                )
                .unwrap(),
        )
    }
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn http_get(addr: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn wait_for_readyz(addr: SocketAddr) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(200)) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let _ = stream.write_all(b"GET /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
            let mut out = String::new();
            if stream.read_to_string(&mut out).is_ok() && out.starts_with("HTTP/1.1 200 OK\r\n") {
                return out;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for GET /readyz to return 200 OK on {addr}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn non_loopback_bind_rejected_by_default_and_health_and_udp_stay_loopback_only() {
    let fixture = Fixture::new();
    let store_path = fixture.dir.path().join("devices.sqlite");
    let store = rusty_tak::device::Store::init(&store_path).unwrap();
    let client_id = store
        .create(&fixture.dir.path().join("client.pem"))
        .unwrap();

    // 1. Default --bind rejects 0.0.0.0 without --allow-non-loopback-bind.
    let output = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .args([
            "--bind",
            "0.0.0.0:0",
            "--cert",
            "server.pem",
            "--key",
            "server.key",
            "--client-ca",
            "ca.pem",
        ])
        .current_dir(fixture.dir.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("loopback"), "unexpected stderr: {stderr}");

    // 2. Duplicate --allow-non-loopback-bind is rejected.
    let output = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .args([
            "--bind",
            "0.0.0.0:0",
            "--allow-non-loopback-bind",
            "--allow-non-loopback-bind",
            "--cert",
            "server.pem",
            "--key",
            "server.key",
            "--client-ca",
            "ca.pem",
        ])
        .current_dir(fixture.dir.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("duplicate option"),
        "{:?}",
        output
    );

    // 3. --health-bind stays strictly loopback-only even with --allow-non-loopback-bind.
    for health_addr in ["0.0.0.0:0", "[::]:0"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args([
                "--bind",
                "0.0.0.0:0",
                "--allow-non-loopback-bind",
                "--health-bind",
                health_addr,
                "--cert",
                "server.pem",
                "--key",
                "server.key",
                "--client-ca",
                "ca.pem",
            ])
            .current_dir(fixture.dir.path())
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("loopback"),
            "expected loopback error for --health-bind {health_addr}, got: {stderr}"
        );
    }

    // 4. --udp-ingest stays strictly loopback-only even with --allow-non-loopback-bind.
    let output = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .args([
            "--bind",
            "0.0.0.0:0",
            "--allow-non-loopback-bind",
            "--device-store",
            store_path.to_str().unwrap(),
            "--udp-ingest",
            "0.0.0.0:0",
            "--udp-ingest-identity",
            &client_id,
            "--cert",
            "server.pem",
            "--key",
            "server.key",
            "--client-ca",
            "ca.pem",
        ])
        .current_dir(fixture.dir.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("loopback"),
        "expected loopback error for --udp-ingest, got: {stderr}"
    );
}

#[test]
fn allow_non_loopback_bind_and_health_bind_serve_mtls_and_readyz() {
    let fixture = Fixture::new();
    let store_path = fixture.dir.path().join("devices.sqlite");
    let store = rusty_tak::device::Store::init(&store_path).unwrap();
    store
        .create(&fixture.dir.path().join("client.pem"))
        .unwrap();

    let mut guard = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args([
                "--bind",
                "0.0.0.0:0",
                "--allow-non-loopback-bind",
                "--health-bind",
                "127.0.0.1:0",
                "--cert",
                "server.pem",
                "--key",
                "server.key",
                "--client-ca",
                "ca.pem",
                "--device-store",
                store_path.to_str().unwrap(),
            ])
            .current_dir(fixture.dir.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let mut stdout = BufReader::new(guard.0.stdout.take().unwrap());
    let mut cot_line = String::new();
    stdout.read_line(&mut cot_line).unwrap();
    let cot_addr: SocketAddr = cot_line
        .trim()
        .strip_prefix("Listening on ")
        .expect("expected Listening on line")
        .parse()
        .unwrap();
    assert!(!cot_addr.ip().is_loopback());

    let mut health_line = String::new();
    stdout.read_line(&mut health_line).unwrap();
    let health_addr: SocketAddr = health_line
        .trim()
        .strip_prefix("Health probe listening on ")
        .expect("expected Health probe listening on line")
        .parse()
        .unwrap();
    assert!(health_addr.ip().is_loopback());

    // Readiness probe returns 200 OK once serving.
    let ready = wait_for_readyz(health_addr);
    assert!(ready.ends_with("\r\n\r\n{\"ready\":true}\n"), "{ready}");

    // Other paths return 404 and non-GET on /readyz returns 405.
    let not_found = http_get(health_addr, "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    assert!(
        not_found.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "{not_found}"
    );
    let wrong_method = http_get(
        health_addr,
        "POST /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert!(
        wrong_method.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"),
        "{wrong_method}"
    );

    // Connect over mTLS to the non-loopback bound CoT listener via 127.0.0.1:<port>
    // and verify heartbeat echo works end-to-end.
    let socket = TcpStream::connect(("127.0.0.1", cot_addr.port())).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut tls = StreamOwned::new(
        ClientConnection::new(
            fixture.tls_client_config(),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap(),
        socket,
    );
    let ping = b"<event version=\"2.0\" uid=\"rt32-ping\" type=\"t-x-c-t\" time=\"2026-12-19T00:00:00Z\" start=\"2026-12-19T00:00:00Z\" stale=\"2026-12-19T00:05:00Z\" how=\"m-g\"><point lat=\"0\" lon=\"0\" hae=\"0\" ce=\"0\" le=\"0\"/></event>";
    tls.write_all(ping).unwrap();
    tls.flush().unwrap();
    let mut echo = vec![0u8; ping.len()];
    tls.read_exact(&mut echo).unwrap();
    assert_eq!(echo, ping);
}
