use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair};
use rusty_tak::{device, profile};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::Path,
    process::Command,
    sync::Arc,
    thread,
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

/// One-request test adapter, deliberately not a second production HTTPS server.
fn get(dir: &Path, client: Arc<rustls::ClientConfig>, target: &str) -> Vec<u8> {
    let (listener, config) = rusty_tak::listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &dir.join("server.pem"),
        &dir.join("server.key"),
        &dir.join("ca.pem"),
    )
    .unwrap();
    let address = listener.local_addr().unwrap();
    let profiles = profile::Store::open(&dir.join("profiles.db")).unwrap();
    let devices = device::Store::open(&dir.join("devices.db")).unwrap();
    let server = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .unwrap();
        let mut stream =
            rustls::StreamOwned::new(rustls::ServerConnection::new(config).unwrap(), socket);
        while stream.conn.is_handshaking() {
            stream.conn.complete_io(&mut stream.sock).unwrap();
        }
        let leaf = stream.conn.peer_certificates().unwrap()[0].to_vec();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            assert!(request.len() < 4096);
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        let request = String::from_utf8(request).unwrap();
        let mut first = request.lines().next().unwrap().split_whitespace();
        let response = profiles.handle(
            &devices,
            Some(&leaf),
            first.next().unwrap(),
            first.next().unwrap(),
        );
        write!(
            stream,
            "HTTP/1.1 {} Result\r\nContent-Length: {}\r\nCache-Control: no-store\r\n",
            response.status,
            response.body.len()
        )
        .unwrap();
        if let Some(digest) = response.sha256 {
            write!(
                stream,
                "ETag: \"{digest}\"\r\nContent-Type: application/zip\r\n"
            )
            .unwrap();
        }
        stream.write_all(b"\r\n").unwrap();
        stream.write_all(&response.body).unwrap();
        stream.flush().unwrap();
        stream.conn.send_close_notify();
        stream.flush().unwrap();
    });
    let socket = TcpStream::connect(address).unwrap();
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let mut client = rustls::StreamOwned::new(
        rustls::ClientConnection::new(client, "localhost".try_into().unwrap()).unwrap(),
        socket,
    );
    write!(client, "GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let mut response = Vec::new();
    client.read_to_end(&mut response).unwrap();
    server.join().unwrap();
    response
}

#[test]
fn assigned_profiles_survive_restart_and_enforce_current_device_identity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut ca = CertificateParams::default();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate().unwrap();
    let cert = ca.self_signed(&key).unwrap();
    fs::write(path.join("ca.pem"), cert.pem()).unwrap();
    let issuer = Issuer::new(ca, key);
    let mut clients = Vec::new();
    let mut leaves = Vec::new();
    for name in ["server", "first", "second"] {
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
            rustls::ClientConfig::builder()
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
    for _ in 0..2 {
        // Each request creates a new TLS listener and opens new store handles.
        let response = get(path, clients[0].clone(), target);
        assert!(response.starts_with(b"HTTP/1.1 200"));
        assert!(response.ends_with(alpha));
        assert!(
            String::from_utf8_lossy(&response)
                .contains(&format!("ETag: \"{}\"", device::identity(alpha)))
        );
    }
    let denied = get(path, clients[1].clone(), target);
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
    let response = get(path, clients[0].clone(), target);
    assert!(response.ends_with(&beta));
    assert!(String::from_utf8_lossy(&response).contains(&device::identity(&beta)));
    admin(
        path,
        &["profile", "remove", "--store", "profiles.db", "--id", &id],
    );
    assert!(get(path, clients[0].clone(), "/api/connection").starts_with(b"HTTP/1.1 204"));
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
    devices.disable(&id).unwrap();
    assert!(get(path, clients[0].clone(), target).starts_with(b"HTTP/1.1 403"));
    assert!(store.assign(&devices, &id, "disabled", alpha).is_err());
    fs::remove_file(path.join("devices.db")).unwrap();
    assert_eq!(
        store
            .handle(&devices, Some(&leaves[0]), "GET", target)
            .status,
        503
    );
    assert!(profile::Store::open(&path.join("missing.db")).is_err());
    assert!(!path.join("missing.db").exists());
}
