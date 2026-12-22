use base64::{Engine, engine::general_purpose::STANDARD};
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName},
};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

struct Fixture {
    dir: tempfile::TempDir,
    ca: CertificateDer<'static>,
    secret: String,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let key = KeyPair::generate().unwrap();
        let ca = params.self_signed(&key).unwrap();
        fs::write(dir.path().join("ca.pem"), ca.pem()).unwrap();
        fs::write(dir.path().join("ca.key"), key.serialize_pem()).unwrap();
        let issuer = Issuer::new(params, key);
        let mut params = CertificateParams::new(vec!["localhost".into()]).unwrap();
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let key = KeyPair::generate().unwrap();
        fs::write(
            dir.path().join("server.pem"),
            params.signed_by(&key, &issuer).unwrap().pem(),
        )
        .unwrap();
        fs::write(dir.path().join("server.key"), key.serialize_pem()).unwrap();
        let secret = rusty_tak::device::identity(&KeyPair::generate().unwrap().serialize_der());
        fs::write(dir.path().join("secret"), &secret).unwrap();
        let result = Self {
            dir,
            ca: ca.der().clone(),
            secret,
        };
        assert!(
            result
                .admin(&["device", "init", "--store", "devices"])
                .status
                .success()
        );
        assert!(result.grant().status.success());
        assert!(
            result
                .admin(&["profile", "init", "--store", "profiles"])
                .status
                .success()
        );
        result
    }
    fn admin(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args(args)
            .current_dir(self.dir.path())
            .output()
            .unwrap()
    }
    fn grant(&self) -> std::process::Output {
        self.admin(&[
            "enrollment",
            "grant",
            "--store",
            "devices",
            "--name",
            "scope",
            "--uid",
            "device-1",
            "--secret-file",
            "secret",
        ])
    }
    fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.dir.path().join("devices")).unwrap()
    }
    fn connect(
        &self,
        addr: SocketAddr,
        cert: Option<(&[u8], &KeyPair)>,
    ) -> StreamOwned<ClientConnection, TcpStream> {
        let mut roots = RootCertStore::empty();
        roots.add(self.ca.clone()).unwrap();
        let builder = ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots);
        let config = match cert {
            Some((cert, key)) => builder
                .with_client_auth_cert(
                    vec![CertificateDer::from(cert.to_vec())],
                    PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
                )
                .unwrap(),
            None => builder.with_no_client_auth(),
        };
        let socket = TcpStream::connect(addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        StreamOwned::new(
            ClientConnection::new(Arc::new(config), ServerName::try_from("localhost").unwrap())
                .unwrap(),
            socket,
        )
    }
    fn request(
        &self,
        server: &Server,
        path: &str,
        body: &str,
        secret: Option<&str>,
        accept: &str,
    ) -> (u16, String, String) {
        let mut stream = self.connect(server.https, None);
        let auth = secret
            .map(|secret| {
                format!(
                    "Authorization: Basic {}\r\n",
                    STANDARD.encode(format!("scope:{secret}"))
                )
            })
            .unwrap_or_default();
        write!(stream, "{} {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Accept: {accept}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n{body}", if body.is_empty() { "GET" } else { "POST" }, body.len()).unwrap();
        stream.flush().unwrap();
        let mut output = Vec::new();
        let result = stream.read_to_end(&mut output);
        assert!(result.is_ok() || result.unwrap_err().kind() == std::io::ErrorKind::UnexpectedEof);
        let output = String::from_utf8(output).unwrap();
        let (headers, body) = output.split_once("\r\n\r\n").unwrap();
        (
            headers.split_whitespace().nth(1).unwrap().parse().unwrap(),
            headers.into(),
            body.into(),
        )
    }
}
struct Server {
    child: Child,
    cot: SocketAddr,
    https: SocketAddr,
    logs: Arc<Mutex<String>>,
    readers: Vec<thread::JoinHandle<()>>,
}
impl Server {
    fn start(fixture: &Fixture) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
            .args([
                "--bind",
                "127.0.0.1:0",
                "--cert",
                "server.pem",
                "--key",
                "server.key",
                "--client-ca",
                "ca.pem",
                "--device-store",
                "devices",
                "--https-bind",
                "127.0.0.1:0",
                "--enrollment-ca-key",
                "ca.key",
                "--profile-store",
                "profiles",
            ])
            .current_dir(fixture.dir.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        let cot = line
            .trim()
            .strip_prefix("Listening on ")
            .unwrap()
            .parse()
            .unwrap();
        line.clear();
        stdout.read_line(&mut line).unwrap();
        let https = line
            .trim()
            .strip_prefix("HTTPS listening on ")
            .unwrap()
            .parse()
            .unwrap();
        let stderr = BufReader::new(child.stderr.take().unwrap());
        let logs = Arc::new(Mutex::new(String::new()));
        let mut readers = Vec::new();
        for input in [
            Box::new(stdout) as Box<dyn BufRead + Send>,
            Box::new(stderr),
        ] {
            let logs = logs.clone();
            readers.push(thread::spawn(move || {
                for line in input.lines() {
                    logs.lock().unwrap().push_str(&line.unwrap());
                }
            }));
        }
        Self {
            child,
            cot,
            https,
            logs,
            readers,
        }
    }
    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for reader in self.readers.drain(..) {
            reader.join().unwrap();
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}
fn make_csr() -> (String, KeyPair) {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec!["attacker.example".into()]).unwrap();
    params
        .distinguished_name
        .push(DnType::CommonName, "untrusted-request-name");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    (params.serialize_request(&key).unwrap().pem().unwrap(), key)
}
fn signed(body: &str) -> Vec<u8> {
    let cert = if body.starts_with('{') {
        body.split("\"signedCert\":\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
    } else {
        body.split("<signedCert>")
            .nth(1)
            .unwrap()
            .split("</signedCert>")
            .next()
            .unwrap()
    };
    STANDARD.decode(cert).unwrap()
}
fn closed(stream: &mut StreamOwned<ClientConnection, TcpStream>) {
    let mut byte = [0];
    match stream.read(&mut byte) {
        Ok(0) => (),
        Err(e)
            if !matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) => {}
        other => panic!("not denied: {other:?}"),
    }
}
const PATH: &str = "/Marti/api/tls/signClient/v2?clientUid=device-1";

// Model RT-19's native body: bare base64 DER, 64 columns, final line ending.
fn native_body(der: &[u8], ending: &str) -> String {
    STANDARD
        .encode(der)
        .as_bytes()
        .chunks(64)
        .map(|line| format!("{}{ending}", std::str::from_utf8(line).unwrap()))
        .collect()
}

#[test]
fn native_line_endings_preserve_signature_and_scope_checks() {
    let fixture = Fixture::new();
    let server = Server::start(&fixture);
    for ending in ["\n", "\r\n"] {
        let (pem, key) = make_csr();
        let der = STANDARD
            .decode(
                pem.lines()
                    .filter(|line| !line.starts_with("---"))
                    .collect::<String>(),
            )
            .unwrap();
        let body = native_body(&der, ending);
        for suffix in ["", " \t\r\n"] {
            let response = fixture.request(
                &server,
                PATH,
                &format!("{body}{suffix}"),
                Some(&fixture.secret),
                "application/xml",
            );
            assert_eq!(response.0, 200, "ending {ending:?}, suffix {suffix:?}");
            let cert = signed(&response.2);
            let (_, parsed) = x509_parser::parse_x509_certificate(&cert).unwrap();
            assert!(!parsed.is_ca());
            assert!(parsed.subject_alternative_name().unwrap().is_none());
            assert_eq!(
                parsed
                    .subject()
                    .iter_common_name()
                    .next()
                    .unwrap()
                    .as_str()
                    .unwrap(),
                "scope"
            );
            let usage = parsed.extended_key_usage().unwrap().unwrap();
            assert!(usage.value.client_auth);
            assert!(!usage.value.server_auth);
            // A verified mTLS handshake proves the issued key is usable.
            let mut stream = fixture.connect(server.cot, Some((&cert, &key)));
            while stream.conn.is_handshaking() {
                stream.conn.complete_io(&mut stream.sock).unwrap();
            }
        }
        let mut forged = der;
        *forged.last_mut().unwrap() ^= 1;
        for malformed in [
            native_body(&forged, ending),
            format!("{body}!\n"),
            format!("{body}\u{2003}"),
            " \t\r\n".into(),
            "not base64!\n".into(),
        ] {
            let response = fixture.request(
                &server,
                PATH,
                &malformed,
                Some(&fixture.secret),
                "application/xml",
            );
            assert_eq!((response.0, response.2.as_str()), (400, ""));
        }
        let response = fixture.request(
            &server,
            &PATH.replace("device-1", "other-device"),
            &body,
            Some(&fixture.secret),
            "application/xml",
        );
        assert_eq!((response.0, response.2.as_str()), (403, ""));
    }
    assert_eq!(
        fixture
            .db()
            .query_row("SELECT count(*) FROM devices", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        4
    );
    assert_eq!(
        fixture
            .db()
            .query_row("SELECT count(*) FROM enrolled_certificates", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        4
    );
    assert_eq!(
        fixture
            .db()
            .query_row("SELECT count(*) FROM memberships", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn enroll_renew_relay_restart_and_disable_entire_scope() {
    let fixture = Fixture::new();
    let mut server = Server::start(&fixture);
    let (csr, key) = make_csr();
    let config = fixture.request(
        &server,
        "/Marti/api/tls/config",
        "",
        None,
        "application/xml",
    );
    assert_eq!(config.0, 200);
    assert!(config.2.contains("certificateConfig"));
    let wrong_secret = "0".repeat(64);
    for secret in [None, Some("wrong"), Some(wrong_secret.as_str())] {
        let response = fixture.request(&server, PATH, &csr, secret, "application/json");
        assert_eq!((response.0, response.2.as_str()), (401, ""));
    }
    let response = fixture.request(
        &server,
        PATH,
        &csr,
        Some(&fixture.secret),
        "application/json",
    );
    assert_eq!(response.0, 200);
    let original = signed(&response.2);
    let original_id = rusty_tak::device::identity(&original);
    assert_eq!(
        fixture
            .db()
            .query_row("SELECT count(*) FROM memberships", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(
        fixture
            .admin(&["channel", "create", "--store", "devices", "--name", "field"])
            .status
            .success()
    );
    assert!(
        fixture
            .admin(&[
                "channel",
                "set",
                "--store",
                "devices",
                "--name",
                "field",
                "--id",
                &original_id,
                "--mode",
                "both"
            ])
            .status
            .success()
    );
    let (_, parsed) = x509_parser::parse_x509_certificate(&original).unwrap();
    assert!(!parsed.is_ca());
    assert!(parsed.subject_alternative_name().unwrap().is_none());
    assert_eq!(
        parsed
            .subject()
            .iter_common_name()
            .next()
            .unwrap()
            .as_str()
            .unwrap(),
        "scope"
    );
    assert!(
        parsed
            .extended_key_usage()
            .unwrap()
            .unwrap()
            .value
            .client_auth
    );
    assert!(
        !parsed
            .extended_key_usage()
            .unwrap()
            .unwrap()
            .value
            .server_auth
    );
    assert_eq!(
        parsed.validity().not_after.timestamp() - parsed.validity().not_before.timestamp(),
        30 * 86400 + 300
    );
    let mut certificates = vec![original.clone()];
    for accept in ["application/xml", "text/plain", "*/*"] {
        let (csr, _) = make_csr();
        let stripped: String = csr
            .lines()
            .filter(|line| !line.starts_with("---"))
            .collect();
        let response = fixture.request(
            &server,
            &PATH.replace("clientUid", "clientUID"),
            &stripped,
            Some(&fixture.secret),
            accept,
        );
        assert_eq!(response.0, 200);
        certificates.push(signed(&response.2));
    }
    // A renewed key reconnects and participates in the existing RT-02 relay.
    assert!(
        fixture
            .admin(&[
                "channel",
                "set",
                "--store",
                "devices",
                "--name",
                "field",
                "--id",
                &original_id,
                "--mode",
                "receive"
            ])
            .status
            .success()
    );
    let (renewal, renewed_key) = make_csr();
    let response = fixture.request(
        &server,
        PATH,
        &renewal,
        Some(&fixture.secret),
        "application/json",
    );
    assert_eq!(response.0, 200);
    let renewed = signed(&response.2);
    assert_ne!(original, renewed);
    assert_eq!(
        fixture
            .db()
            .query_row(
                "SELECT count(*) FROM memberships WHERE send<>0 OR receive<>1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(
        fixture
            .db()
            .query_row("SELECT count(*) FROM memberships", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        5
    );
    assert!(
        fixture
            .admin(&[
                "channel",
                "set",
                "--store",
                "devices",
                "--name",
                "field",
                "--id",
                &original_id,
                "--mode",
                "none"
            ])
            .status
            .success()
    );
    assert_eq!(
        fixture
            .db()
            .query_row("SELECT count(*) FROM memberships", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(
        fixture
            .admin(&[
                "channel",
                "set",
                "--store",
                "devices",
                "--name",
                "field",
                "--id",
                &original_id,
                "--mode",
                "both"
            ])
            .status
            .success()
    );
    server.stop();
    assert!(!server.logs.lock().unwrap().contains(&fixture.secret));
    server = Server::start(&fixture);
    let mut receiver = fixture.connect(server.cot, Some((&original, &key)));
    receiver.write_all(b"<event uid=\"ready\"/>").unwrap();
    receiver.flush().unwrap();
    thread::sleep(Duration::from_millis(150));
    let mut sender = fixture.connect(server.cot, Some((&renewed, &renewed_key)));
    let event = b"<event uid=\"renewed\"><detail><unknown/></detail></event>";
    sender.write_all(event).unwrap();
    sender.flush().unwrap();
    let mut received = vec![0; event.len()];
    receiver.read_exact(&mut received).unwrap();
    assert_eq!(received, event);
    let id = rusty_tak::device::identity(&original);
    assert!(
        fixture
            .admin(&["device", "disable", "--store", "devices", "--id", &id])
            .status
            .success()
    );
    closed(&mut receiver);
    closed(&mut sender);
    assert_eq!(
        fixture
            .request(
                &server,
                PATH,
                &renewal,
                Some(&fixture.secret),
                "application/json"
            )
            .0,
        401
    );
    assert!(!fixture.grant().status.success());
    let store = rusty_tak::device::Store::open(&fixture.dir.path().join("devices")).unwrap();
    for cert in certificates.iter().chain([&renewed]) {
        assert!(store.authorize(&rusty_tak::device::identity(cert)).is_err());
    }
    server.stop();
    assert!(!server.logs.lock().unwrap().contains(&fixture.secret));
    server = Server::start(&fixture);
    let mut denied = fixture.connect(server.cot, Some((&renewed, &renewed_key)));
    let _ = denied.write_all(b"<event/>");
    closed(&mut denied);
    assert_eq!(
        fixture
            .request(
                &server,
                PATH,
                &renewal,
                Some(&fixture.secret),
                "application/json"
            )
            .0,
        401
    );
    server.stop();
    let logs = server.logs.lock().unwrap();
    assert!(!logs.contains(&fixture.secret));
    assert!(!logs.contains("Authorization"));
    assert!(!logs.contains("CERTIFICATE REQUEST"));
}

#[test]
fn scope_expiry_invalid_csr_and_transaction_failure_deny_without_new_devices() {
    let fixture = Fixture::new();
    let server = Server::start(&fixture);
    let (csr, _) = make_csr();
    assert_eq!(
        fixture
            .request(
                &server,
                &PATH.replace("device-1", "device-2"),
                &csr,
                Some(&fixture.secret),
                "application/json"
            )
            .0,
        403
    );
    assert_eq!(
        fixture
            .request(
                &server,
                PATH,
                "broken",
                Some(&fixture.secret),
                "application/json"
            )
            .0,
        400
    );
    let mut forged = STANDARD
        .decode(
            csr.lines()
                .filter(|line| !line.starts_with("---"))
                .collect::<String>(),
        )
        .unwrap();
    *forged.last_mut().unwrap() ^= 1;
    assert_eq!(
        fixture
            .request(
                &server,
                PATH,
                &STANDARD.encode(forged),
                Some(&fixture.secret),
                "application/json"
            )
            .0,
        400
    );
    fixture
        .db()
        .execute_batch("UPDATE enrollment_scopes SET expires=0")
        .unwrap();
    assert_eq!(
        fixture
            .request(
                &server,
                PATH,
                &csr,
                Some(&fixture.secret),
                "application/json"
            )
            .0,
        401
    );
    fixture.db().execute_batch("UPDATE enrollment_scopes SET expires=9999999999; CREATE TRIGGER fail_insert BEFORE INSERT ON enrolled_certificates BEGIN SELECT RAISE(ABORT, 'test'); END;").unwrap();
    assert_eq!(
        fixture
            .request(
                &server,
                PATH,
                &csr,
                Some(&fixture.secret),
                "application/json"
            )
            .0,
        500
    );
    assert_eq!(
        fixture
            .db()
            .query_row("SELECT count(*) FROM devices", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(
        fixture
            .admin(&[
                "enrollment",
                "disable",
                "--store",
                "devices",
                "--name",
                "scope"
            ])
            .status
            .success()
    );
    assert_eq!(
        fixture
            .request(
                &server,
                PATH,
                &csr,
                Some(&fixture.secret),
                "application/json"
            )
            .0,
        401
    );
}

#[test]
fn https_rejects_ambiguous_and_oversized_requests_and_mismatched_ca_key() {
    let fixture = Fixture::new();
    let server = Server::start(&fixture);
    for headers in [
        "Content-Length: 65537\r\n",
        "Content-Length: 1\r\nContent-Length: 1\r\n",
        "Transfer-Encoding: chunked\r\n",
        "Authorization: Basic one\r\nAuthorization: Basic two\r\n",
    ] {
        let mut stream = fixture.connect(server.https, None);
        write!(
            stream,
            "POST {PATH} HTTP/1.1\r\nHost: localhost\r\n{headers}\r\n"
        )
        .unwrap();
        stream.flush().unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        assert!(line.starts_with("HTTP/1.1 400"), "{line}");
    }
    // The service remains healthy after rejecting malformed requests.
    assert_eq!(
        fixture
            .request(
                &server,
                "/Marti/api/tls/config",
                "",
                None,
                "application/xml"
            )
            .0,
        200
    );
    fs::write(
        fixture.dir.path().join("wrong.key"),
        KeyPair::generate().unwrap().serialize_pem(),
    )
    .unwrap();
    assert!(
        rusty_tak::enrollment::Enrollment::new(
            rusty_tak::device::Store::open(&fixture.dir.path().join("devices")).unwrap(),
            &fixture.dir.path().join("ca.pem"),
            &fixture.dir.path().join("wrong.key")
        )
        .is_err()
    );
}

#[test]
fn enrollment_profile_endpoint_returns_204_for_get_and_404_for_other_methods() {
    let fixture = Fixture::new();
    let server = Server::start(&fixture);

    // Immediately after signClient/v2 succeeds, ATAK 5.5.1.8 requests
    // GET /Marti/api/tls/profile/enrollment?clientUid=<UID>.
    for target in [
        "/Marti/api/tls/profile/enrollment?clientUid=device-1",
        "/Marti/api/tls/profile/enrollment",
    ] {
        for secret in [None, Some(fixture.secret.as_str())] {
            let (status, headers, body) =
                fixture.request(&server, target, "", secret, "application/zip");
            assert_eq!(status, 204, "target={target}, headers={headers}");
            assert!(
                body.is_empty(),
                "204 response body must be empty for {target}"
            );
        }
    }

    // Fail-closed: non-GET methods must return 404 with empty body.
    for method in ["POST", "PUT", "DELETE", "HEAD"] {
        let mut stream = fixture.connect(server.https, None);
        write!(
            stream,
            "{method} /Marti/api/tls/profile/enrollment?clientUid=device-1 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n"
        )
        .unwrap();
        stream.flush().unwrap();
        let mut output = Vec::new();
        let result = stream.read_to_end(&mut output);
        assert!(result.is_ok() || result.unwrap_err().kind() == std::io::ErrorKind::UnexpectedEof);
        let output = String::from_utf8(output).unwrap();
        let (headers, body) = output.split_once("\r\n\r\n").unwrap();
        let status: u16 = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert_eq!(status, 404, "method={method}, headers={headers}");
        assert!(
            body.is_empty(),
            "404 response body must be empty for {method}"
        );
    }
}
