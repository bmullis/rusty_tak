use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair};
use rusty_tak::{device, profile};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
};

fn admin(dir: &Path, args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

struct Server {
    child: Child,
    address: SocketAddr,
}
impl Server {
    fn command(dir: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rusty-tak"));
        command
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
                "devices.db",
                "--https-bind",
                "127.0.0.1:0",
                "--enrollment-ca-key",
                "ca.key",
                "--profile-store",
                "profiles.db",
                "--encoding",
                "tak-v1",
            ])
            .current_dir(dir);
        command
    }
    fn start(dir: &Path) -> Self {
        let mut child = Self::command(dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        assert!(line.starts_with("Listening on "));
        line.clear();
        output.read_line(&mut line).unwrap();
        let address = line
            .trim()
            .strip_prefix("HTTPS listening on ")
            .unwrap()
            .parse()
            .unwrap();
        Self { child, address }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn get(server: &Server, client: Arc<rustls::ClientConfig>, target: &str) -> Vec<u8> {
    let socket = TcpStream::connect(server.address).unwrap();
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    socket
        .set_write_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let mut client = rustls::StreamOwned::new(
        rustls::ClientConnection::new(client, "localhost".try_into().unwrap()).unwrap(),
        socket,
    );
    // Headers and query identity hints must never override the TLS leaf.
    write!(
        client,
        "GET {target} HTTP/1.1\r\nHost: localhost\r\nX-SSL-Client-Cert: first.pem\r\n\r\n"
    )
    .unwrap();
    let mut response = Vec::new();
    client.read_to_end(&mut response).unwrap();
    response
}

fn assert_profile(response: &[u8], archive: &[u8]) {
    let split = response
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .unwrap();
    let headers = std::str::from_utf8(&response[..split]).unwrap();
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: application/zip\r\n"));
    assert!(headers.contains("Cache-Control: no-store\r\n"));
    assert!(headers.contains(&format!("Content-Length: {}\r\n", archive.len())));
    assert!(headers.ends_with(&format!("ETag: \"{}\"", device::identity(archive))));
    assert_eq!(&response[split + 4..], archive);
}

#[test]
fn assigned_profiles_survive_restart_and_enforce_current_device_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut ca = CertificateParams::default();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
    let key = KeyPair::generate().unwrap();
    let cert = ca.self_signed(&key).unwrap();
    fs::write(path.join("ca.pem"), cert.pem()).unwrap();
    fs::write(path.join("ca.key"), key.serialize_pem()).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.der().clone()).unwrap();
    let anonymous = Arc::new(
        rustls::ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );
    let issuer = Issuer::new(ca, key);
    let mut clients = Vec::new();
    let mut leaves = Vec::new();
    for name in ["server", "first", "second", "unknown"] {
        let mut params = CertificateParams::new(vec!["localhost".into()]).unwrap();
        params.extended_key_usages = vec![if name == "server" {
            ExtendedKeyUsagePurpose::ServerAuth
        } else {
            ExtendedKeyUsagePurpose::ClientAuth
        }];
        let key = KeyPair::generate().unwrap();
        let leaf = params.signed_by(&key, &issuer).unwrap();
        fs::write(path.join(format!("{name}.pem")), leaf.pem()).unwrap();
        if name == "server" {
            fs::write(path.join("server.key"), key.serialize_pem()).unwrap();
            continue;
        }
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.der().clone()).unwrap();
        clients.push(Arc::new(
            rustls::ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_client_auth_cert(
                    vec![leaf.der().clone()],
                    rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
                )
                .unwrap(),
        ));
        leaves.push(leaf.der().to_vec());
    }
    admin(path, &["device", "init", "--store", "devices.db"]);
    fs::write(
        path.join("secret"),
        device::identity(&KeyPair::generate().unwrap().serialize_der()),
    )
    .unwrap();
    admin(
        path,
        &[
            "enrollment",
            "grant",
            "--store",
            "devices.db",
            "--name",
            "synthetic",
            "--uid",
            "synthetic",
            "--secret-file",
            "secret",
        ],
    );
    for name in ["first.pem", "second.pem"] {
        admin(
            path,
            &["device", "create", "--store", "devices.db", "--cert", name],
        );
    }
    admin(path, &["profile", "init", "--store", "profiles.db"]);
    let id = device::identity(&leaves[0]);
    // Synthetic TAK archives contain no certificates, passwords or device data.
    let alpha = include_bytes!("fixtures/profile-alpha.zip");
    fs::write(path.join("alpha.zip"), alpha).unwrap();
    admin(
        path,
        &[
            "profile",
            "assign",
            "--store",
            "profiles.db",
            "--devices",
            "devices.db",
            "--id",
            &id,
            "--name",
            "synthetic",
            "--file",
            "alpha.zip",
        ],
    );
    let target = "/Marti/api/device/profile/connection?syncSecago=0&name=synthetic";
    let mut server = Server::start(path);
    assert_profile(&get(&server, clients[0].clone(), target), alpha);
    for _ in 0..2 {
        // Stop and restart the compiled binary against the same durable stores.
        drop(server);
        server = Server::start(path);
        let response = get(&server, clients[0].clone(), target);
        assert_profile(&response, alpha);
    }
    let missing = get(&server, anonymous.clone(), target);
    assert!(missing.starts_with(b"HTTP/1.1 401 Unauthorized"));
    assert!(!String::from_utf8_lossy(&missing).contains("ETag:"));
    assert!(get(&server, clients[2].clone(), target).starts_with(b"HTTP/1.1 403 Forbidden"));
    assert!(get(&server, anonymous, "/Marti/api/tls/config").starts_with(b"HTTP/1.1 200 OK"));
    let denied = get(&server, clients[1].clone(), target);
    assert!(denied.starts_with(b"HTTP/1.1 204"));
    assert!(!denied.windows(alpha.len()).any(|w| w == alpha));
    let beta = include_bytes!("fixtures/profile-beta.zip").to_vec();
    fs::write(path.join("beta.zip"), &beta).unwrap();
    admin(
        path,
        &[
            "profile",
            "assign",
            "--store",
            "profiles.db",
            "--devices",
            "devices.db",
            "--id",
            &id,
            "--name",
            "replacement",
            "--file",
            "beta.zip",
        ],
    );
    let response = get(&server, clients[0].clone(), target);
    assert_profile(&response, &beta);
    drop(server);
    server = Server::start(path);
    assert_profile(&get(&server, clients[0].clone(), "/api/connection"), &beta);
    admin(
        path,
        &["profile", "remove", "--store", "profiles.db", "--id", &id],
    );
    assert!(get(&server, clients[0].clone(), "/api/connection").starts_with(b"HTTP/1.1 204"));
    drop(server);
    server = Server::start(path);
    assert!(get(&server, clients[0].clone(), target).starts_with(b"HTTP/1.1 204 No Content"));
    let devices = device::Store::open(&path.join("devices.db")).unwrap();
    let store = profile::Store::open(&path.join("profiles.db")).unwrap();
    assert_eq!(store.handle(&devices, None, "GET", target).status, 401);
    assert_eq!(
        store
            .handle(&devices, Some(b"unknown"), "GET", target)
            .status,
        403
    );
    assert_eq!(
        store
            .handle(&devices, Some(&leaves[0]), "POST", target)
            .status,
        405
    );
    assert_eq!(
        store
            .handle(&devices, Some(&leaves[0]), "GET", "/profiles/synthetic")
            .status,
        404
    );
    assert!(
        store
            .assign(
                &devices,
                &id,
                "large",
                &vec![0; profile::MAX_PROFILE_BYTES + 1]
            )
            .is_err()
    );
    store.assign(&devices, &id, "again", alpha).unwrap();
    fs::rename(path.join("profiles.db"), path.join("profiles.saved")).unwrap();
    assert!(
        get(&server, clients[0].clone(), target).starts_with(b"HTTP/1.1 503 Service Unavailable")
    );
    let missing_store = Server::command(path).output().unwrap();
    assert!(!missing_store.status.success());
    assert!(missing_store.stdout.is_empty());
    assert!(!path.join("profiles.db").exists());
    fs::rename(path.join("profiles.saved"), path.join("profiles.db")).unwrap();
    assert_profile(&get(&server, clients[0].clone(), target), alpha);
    devices.disable(&id).unwrap();
    assert!(get(&server, clients[0].clone(), target).starts_with(b"HTTP/1.1 403"));
    assert!(store.assign(&devices, &id, "disabled", alpha).is_err());
    fs::remove_file(path.join("devices.db")).unwrap();
    assert!(
        get(&server, clients[0].clone(), target).starts_with(b"HTTP/1.1 503 Service Unavailable")
    );
    assert_eq!(
        store
            .handle(&devices, Some(&leaves[0]), "GET", target)
            .status,
        503
    );
    assert!(profile::Store::open(&path.join("missing.db")).is_err());
    assert!(!path.join("missing.db").exists());
}
