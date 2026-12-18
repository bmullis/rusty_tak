//! Real executable, shared HTTPS transport, private synthetic credentials.
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rusty_tak::{device, package};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};

const ZIP: &[u8] = include_bytes!("fixtures/rt11.zip");

fn admin(path: &Path, args: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
        .args(args)
        .current_dir(path)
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
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Server {
    fn start(path: &Path) -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_rusty-tak"))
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
                "--package-store",
                "packages.db",
                "--package-origin",
                "https://localhost:8443",
            ])
            .current_dir(path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut result = Self {
            child,
            address: "127.0.0.1:0".parse().unwrap(),
        };
        let mut reader = BufReader::new(result.child.stdout.take().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("Listening on "), "{line}");
        line.clear();
        reader.read_line(&mut line).unwrap();
        result.address = line
            .trim()
            .strip_prefix("HTTPS listening on ")
            .unwrap()
            .parse()
            .unwrap();
        result
    }
    fn connect(
        &self,
        client: Arc<rustls::ClientConfig>,
    ) -> rustls::StreamOwned<rustls::ClientConnection, TcpStream> {
        let socket = TcpStream::connect(self.address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        rustls::StreamOwned::new(
            rustls::ClientConnection::new(client, "localhost".try_into().unwrap()).unwrap(),
            socket,
        )
    }
    fn request(
        &self,
        client: Arc<rustls::ClientConfig>,
        method: &str,
        target: &str,
        body: &[u8],
    ) -> (u16, Vec<u8>) {
        let mut stream = self.connect(client);
        write!(stream,"{method} {target} HTTP/1.1\r\nHost: localhost\r\nContent-Type: multipart/form-data; boundary=rt11-boundary\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
        stream.write_all(body).unwrap();
        stream.flush().unwrap();
        response(&mut stream)
    }
}
fn response(stream: &mut impl Read) -> (u16, Vec<u8>) {
    let mut output = Vec::new();
    stream.read_to_end(&mut output).unwrap();
    let end = output.windows(4).position(|s| s == b"\r\n\r\n").unwrap();
    let status = std::str::from_utf8(&output[..end])
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, output[end + 4..].to_vec())
}

#[test]
fn compiled_server_packages_survive_restart_and_deny_outside_clients() {
    check_packages(ZIP, "rt11.zip");
}

#[test]
fn compiled_server_native_atak_discovery_and_download() {
    check_packages(
        include_bytes!("../docs/evidence/rt-19/rt19.zip"),
        "rt19.zip",
    );
}

fn check_packages(zip: &[u8], filename: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut ca = CertificateParams::default();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let key = KeyPair::generate().unwrap();
    let cert = ca.self_signed(&key).unwrap();
    fs::write(path.join("ca.pem"), cert.pem()).unwrap();
    fs::write(path.join("ca.key"), key.serialize_pem()).unwrap();
    let issuer = Issuer::new(ca, key);
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.der().clone()).unwrap();
    let anonymous = Arc::new(
        rustls::ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots.clone())
            .with_no_client_auth(),
    );
    let mut clients = Vec::new();
    let mut ids = Vec::new();
    for name in ["server", "sender", "recipient", "outside"] {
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
        ids.push(device::identity(leaf.der()));
        clients.push(Arc::new(
            rustls::ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots.clone())
                .with_client_auth_cert(
                    vec![leaf.der().clone()],
                    rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
                )
                .unwrap(),
        ));
    }
    admin(path, &["device", "init", "--store", "devices.db"]);
    admin(path, &["package", "init", "--store", "packages.db"]);
    fs::write(
        path.join("secret"),
        device::identity(b"isolated RT11 enrollment scope"),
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
            "rt11",
            "--uid",
            "rt11",
            "--secret-file",
            "secret",
        ],
    );
    for name in ["sender.pem", "recipient.pem", "outside.pem"] {
        admin(
            path,
            &["device", "create", "--store", "devices.db", "--cert", name],
        );
    }
    for name in ["alpha", "beta"] {
        admin(
            path,
            &["channel", "create", "--store", "devices.db", "--name", name],
        );
    }
    for (i, channel, mode) in [
        (0, "alpha", "send"),
        (1, "alpha", "receive"),
        (2, "beta", "both"),
    ] {
        admin(
            path,
            &[
                "channel",
                "set",
                "--store",
                "devices.db",
                "--name",
                channel,
                "--id",
                &ids[i],
                "--mode",
                mode,
            ],
        );
    }
    let server = Server::start(path);
    assert_eq!(
        server
            .request(anonymous.clone(), "GET", "/Marti/api/tls/config", &[])
            .0,
        200
    );
    let mut body=format!("--rt11-boundary\r\nContent-Disposition: form-data; name=\"assetfile\"; filename=\"{filename}\"\r\nContent-Type: application/zip\r\n\r\n").into_bytes();
    body.extend(zip);
    body.extend(b"\r\n--rt11-boundary--\r\n");
    let hash = device::identity(zip);
    let content = format!("/Marti/sync/content?hash={hash}");
    let meta = format!("/Marti/api/sync/metadata/{hash}/tool");
    let upload = "/Marti/sync/missionupload?channel=alpha";
    assert_eq!(
        server.request(anonymous.clone(), "POST", upload, &body).0,
        401
    );
    assert_eq!(
        server.request(clients[1].clone(), "POST", upload, &body).0,
        403
    );
    let uploaded = server.request(clients[0].clone(), "POST", upload, &body);
    assert_eq!(uploaded.0, 200);
    assert_eq!(
        uploaded.1,
        format!("https://localhost:8443{meta}").as_bytes()
    );
    assert_eq!(
        server
            .request(clients[0].clone(), "PUT", &meta, b"missionpackage")
            .0,
        200
    );
    drop(server);
    let server = Server::start(path);
    let downloaded = server.request(clients[1].clone(), "GET", &content, &[]);
    assert_eq!(downloaded.0, 200);
    assert_eq!(downloaded.1, zip);
    assert_eq!(device::identity(&downloaded.1), hash);
    assert_eq!(server.request(clients[1].clone(), "GET", &meta, &[]).1, zip);
    assert_eq!(
        server.request(clients[1].clone(), "HEAD", &content, &[]),
        (200, vec![])
    );
    for target in [&content, &meta] {
        assert_eq!(
            server.request(clients[2].clone(), "GET", target, &[]).0,
            404
        );
        assert_eq!(server.request(anonymous.clone(), "GET", target, &[]).0, 401);
    }
    for target in [
        "/Marti/api/sync/search".to_string(),
        format!("/Marti/api/sync/search?hash={hash}"),
    ] {
        let listed = server.request(clients[1].clone(), "GET", &target, &[]);
        let listed: serde_json::Value = serde_json::from_slice(&listed.1).unwrap();
        assert_eq!(listed["data"][0]["hash"], hash);
        assert_eq!(
            listed["data"][0]["keywords"],
            serde_json::json!(["missionpackage"])
        );
        let denied = server.request(clients[2].clone(), "GET", &target, &[]);
        assert_eq!(denied.0, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&denied.1).unwrap()["data"],
            serde_json::json!([])
        );
    }
    let native = "/Marti/sync/search?keywords=missionpackage";
    let listed = server.request(clients[1].clone(), "GET", native, &[]);
    assert_eq!(listed.0, 200);
    let listed: serde_json::Value = serde_json::from_slice(&listed.1).unwrap();
    assert_eq!(listed["resultCount"], 1);
    let item = &listed["results"][0];
    assert_eq!(item["Hash"], hash);
    assert_eq!(item["UID"], hash);
    assert_eq!(item["Name"], filename);
    assert_eq!(item["Size"], zip.len().to_string());
    assert_eq!(item["MIMEType"], "application/zip");
    assert_eq!(item["Keywords"], serde_json::json!(["missionpackage"]));
    assert_eq!(item["EXPIRATION"], "-1");
    assert_eq!(item["Tool"], "public");
    assert_eq!(item["SubmissionUser"], ids[0]);
    assert!(item["CreatorUid"].is_null());
    assert!(item["PrimaryKey"].as_str().unwrap().parse::<i64>().unwrap() > 0);
    assert!(
        item["SubmissionDateTime"]
            .as_str()
            .unwrap()
            .ends_with(".000Z")
    );
    // ATAK constructs the content URL using the returned Hash.
    let link = format!(
        "/Marti/sync/content?hash={}",
        item["Hash"].as_str().unwrap()
    );
    let downloaded = server.request(clients[1].clone(), "GET", &link, &[]);
    assert_eq!(downloaded.0, 200);
    assert_eq!(device::identity(&downloaded.1), hash);
    for client in [clients[0].clone(), clients[2].clone()] {
        let denied = server.request(client, "GET", native, &[]);
        assert_eq!(denied.0, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&denied.1).unwrap(),
            serde_json::json!({"resultCount":0,"results":[]})
        );
    }
    assert_eq!(server.request(anonymous.clone(), "GET", native, &[]).0, 401);
    assert_eq!(
        server.request(clients[1].clone(), "POST", native, &[]).0,
        405
    );
    // Declare an oversized body without transmitting or allocating it.
    let mut stream = server.connect(clients[0].clone());
    write!(
        stream,
        "POST {upload} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
        package::MAX_REQUEST_BYTES + 1
    )
    .unwrap();
    stream.flush().unwrap();
    assert_eq!(response(&mut stream).0, 413);
    let mut stream = server.connect(clients[0].clone());
    write!(
        stream,
        "POST {upload} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1000\r\n\r\npartial"
    )
    .unwrap();
    stream.flush().unwrap();
    drop(stream);
    let all = server.request(clients[1].clone(), "GET", "/Marti/api/sync/search", &[]);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&all.1).unwrap()["data"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    admin(
        path,
        &[
            "channel",
            "set",
            "--store",
            "devices.db",
            "--name",
            "alpha",
            "--id",
            &ids[1],
            "--mode",
            "none",
        ],
    );
    assert_eq!(
        server.request(clients[1].clone(), "GET", &content, &[]).0,
        404
    );
    let revoked = server.request(clients[1].clone(), "GET", native, &[]);
    assert_eq!(revoked.0, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&revoked.1).unwrap(),
        serde_json::json!({"resultCount":0,"results":[]})
    );
    assert_eq!(
        server
            .request(anonymous, "GET", "/Marti/api/tls/config", &[])
            .0,
        200
    );
}
