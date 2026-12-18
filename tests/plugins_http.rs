//! Real executable, shared HTTPS transport, private synthetic credentials.
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rusty_tak::{device, plugin};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};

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
                "--plugin-store",
                "plugins.db",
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
fn compiled_catalog_https() {
    check_catalog(false);
}

#[test]
#[ignore = "requires external pinned signed APKs; set RT28D_FIXTURES"]
fn pinned_signed_catalog_https() {
    check_catalog(true);
}

fn check_catalog(signed: bool) {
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
    for name in ["server", "sender", "recipient", "outside", "unknown"] {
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
    admin(path, &["plugin", "init", "--store", "plugins.db"]);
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
    exercise(path, clients, ids, anonymous, signed);
}

fn archive(member: &str) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    writer
        .start_file(member, zip::write::SimpleFileOptions::default())
        .unwrap();
    writer
        .write_all(b"inert synthetic manifest; never executed")
        .unwrap();
    writer.finish().unwrap().into_inner()
}

fn exercise(
    path: &Path,
    clients: Vec<Arc<rustls::ClientConfig>>,
    ids: Vec<String>,
    anonymous: Arc<rustls::ClientConfig>,
    signed: bool,
) {
    let pins: serde_json::Value =
        serde_json::from_str(include_str!("../docs/evidence/rt-28d/fixtures/pins.json")).unwrap();
    let mut artifacts = Vec::new();
    for (label, version) in [("compatible", "5.5.1"), ("incompatible", "0.0.0")] {
        let filename = format!("rt28d-{label}.apk");
        let bytes = if signed {
            let root = std::env::var("RT28D_FIXTURES")
                .expect("set RT28D_FIXTURES to retained signed fixtures");
            let bytes = fs::read(Path::new(&root).join(&filename)).unwrap();
            assert_eq!(
                device::identity(&bytes),
                pins["artifacts"][label]["sha256"].as_str().unwrap()
            );
            bytes
        } else {
            archive("AndroidManifest.xml")
        };
        let icon = if signed {
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
            let name = zip
                .file_names()
                .map(Result::unwrap)
                .find(|name| name.ends_with(".png"))
                .unwrap()
                .into_owned();
            let mut icon = Vec::new();
            zip.by_name(&name).unwrap().read_to_end(&mut icon).unwrap();
            icon
        } else {
            b"\x89PNG\r\n\x1a\nsynthetic".to_vec()
        };
        let meta = serde_json::json!({"repository":version,"channel":"alpha","package":format!("org.rustytak.rt28d.{label}"),"filename":filename,"name":format!("RT28d {label}"),"version":"1.0","revision":1,"min_sdk":21,"description":"Synthetic no-op RT-28d fixture","tak_prerequisite":format!("com.atakmap.app@{version}.CIV"),"sha256":device::identity(&bytes)});
        fs::write(path.join("metadata.json"), meta.to_string()).unwrap();
        fs::write(path.join("artifact.apk"), &bytes).unwrap();
        fs::write(path.join("icon.png"), &icon).unwrap();
        admin(
            path,
            &[
                "plugin",
                "publish",
                "--store",
                "plugins.db",
                "--metadata",
                "metadata.json",
                "--file",
                "artifact.apk",
                "--icon",
                "icon.png",
            ],
        );
        artifacts.push((filename, version, bytes, meta, icon));
    }
    for round in 1..=2 {
        let server = Server::start(path);
        assert_eq!(
            server
                .request(clients[3].clone(), "GET", "/api/packages/product.infz", &[])
                .0,
            403
        );
        let mut spoof = server.connect(anonymous.clone());
        write!(spoof, "GET /api/packages/product.infz HTTP/1.1\r\nHost: localhost\r\nX-Ssl-Cert: forged\r\nAuthorization: Basic Zm9vOmJhcg==\r\n\r\n").unwrap();
        spoof.flush().unwrap();
        assert_eq!(response(&mut spoof).0, 401);
        for (filename, version, bytes, _, _) in &artifacts {
            let artifact = format!("/api/packages/{filename}");
            let index = format!("/api/packages/{version}/product.infz");
            for route in [
                &artifact,
                &index,
                &"/api/packages/repositories.inf".to_string(),
                &"/api/packages/product.infz".to_string(),
            ] {
                assert_eq!(server.request(anonymous.clone(), "GET", route, &[]).0, 401);
                assert_eq!(server.request(clients[0].clone(), "GET", route, &[]).0, 404); // send-only
                assert_eq!(server.request(clients[2].clone(), "GET", route, &[]).0, 404); // other channel
            }
            let (status, body) = server.request(clients[1].clone(), "GET", &artifact, &[]);
            assert_eq!(status, 200);
            assert_eq!(&body, bytes);
            assert_eq!(
                server
                    .request(
                        clients[1].clone(),
                        "GET",
                        &format!("/api/packages/0.0.0/{filename}"),
                        &[]
                    )
                    .1,
                *bytes
            );
            let (status, body) = server.request(clients[1].clone(), "GET", &index, &[]);
            assert_eq!(status, 200);
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(body)).unwrap();
            assert_eq!(zip.len(), 2);
            assert!(
                zip.file_names()
                    .map(Result::unwrap)
                    .all(|n| !n.contains('/') && !n.contains(".."))
            );
            let mut csv = String::new();
            zip.by_name("product.inf")
                .unwrap()
                .read_to_string(&mut csv)
                .unwrap();
            let fields: Vec<_> = csv.trim().split(',').collect();
            assert_eq!(fields.len(), 13);
            assert_eq!(fields[6], filename);
            assert_eq!(fields[9], device::identity(bytes));
            assert_eq!(fields[11], format!("com.atakmap.app@{version}.CIV"));
            assert_eq!(fields[12], bytes.len().to_string());
            println!(
                "round={round} signed={signed} index={version} prerequisite={} sha256={} bytes={} exact_download=true",
                fields[11], fields[9], fields[12]
            );
            let mut stream = server.connect(clients[1].clone());
            write!(
                stream,
                "HEAD {artifact} HTTP/1.1\r\nHost: localhost\r\n\r\n"
            )
            .unwrap();
            stream.flush().unwrap();
            let mut out = String::new();
            stream.read_to_string(&mut out).unwrap();
            assert!(out.contains(&format!("Content-Length: {}\r\n", bytes.len())));
            assert!(out.ends_with("\r\n\r\n"));
            let mut stream = server.connect(clients[1].clone());
            write!(
                stream,
                "GET {artifact} HTTP/1.1\r\nHost: localhost\r\nRange: bytes=0-6\r\n\r\n"
            )
            .unwrap();
            stream.flush().unwrap();
            assert_eq!(response(&mut stream), (206, bytes[..7].to_vec()));
        }
        let (status, body) = server.request(
            clients[1].clone(),
            "GET",
            "/api/packages/repositories.inf",
            &[],
        );
        assert_eq!(status, 200);
        assert_eq!(body, b"0.0.0\n5.5.1\n");
        let (status, body) =
            server.request(clients[1].clone(), "GET", "/api/packages/product.infz", &[]);
        assert_eq!(status, 200);
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(body)).unwrap();
        let mut csv = String::new();
        zip.by_name("product.inf")
            .unwrap()
            .read_to_string(&mut csv)
            .unwrap();
        assert_eq!(csv.lines().count(), 2);
        for route in [
            "/api/packages/missing.apk",
            "/api/packages/9.9.9/product.infz",
            "/api/packages/../product.infz",
            "/api/packages/%2e%2e/product.infz",
        ] {
            assert_eq!(server.request(clients[1].clone(), "GET", route, &[]).0, 404);
        }
        assert_eq!(
            server
                .request(clients[1].clone(), "POST", "/api/packages", &[])
                .0,
            405
        );
        println!(
            "round={round} anonymous=401 send_only=404 other_channel=404 all_version_rows=2 traversal=404 range=206 head=correct"
        );
        drop(server);
    }
    let store = plugin::Store::open(&path.join("plugins.db")).unwrap();
    let (_, _, bytes, meta, icon) = &artifacts[0];
    for member in [
        "../AndroidManifest.xml",
        "/AndroidManifest.xml",
        "a/../../AndroidManifest.xml",
        "a\\AndroidManifest.xml",
    ] {
        let bad = archive(member);
        let mut m = meta.clone();
        m["sha256"] = device::identity(&bad).into();
        assert!(store.publish(&m, &bad, icon).is_err());
    }
    let mut m = meta.clone();
    m["sha256"] = device::identity(b"wrong").into();
    assert!(store.publish(&m, bytes, icon).is_err());
    let mut m = meta.clone();
    m["tak_prerequisite"] = serde_json::Value::Null;
    assert!(store.publish(&m, bytes, icon).is_err());
    assert!(
        store
            .publish(meta, &vec![0; plugin::MAX_ARTIFACT_BYTES + 1], icon)
            .is_err()
    );
    let server = Server::start(path);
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
        server
            .request(clients[1].clone(), "GET", "/api/packages/product.infz", &[])
            .0,
        404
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
            "receive",
        ],
    );
    admin(
        path,
        &[
            "plugin",
            "remove",
            "--store",
            "plugins.db",
            "--filename",
            "rt28d-incompatible.apk",
        ],
    );
    assert_eq!(
        server
            .request(
                clients[1].clone(),
                "GET",
                "/api/packages/rt28d-incompatible.apk",
                &[]
            )
            .0,
        404
    );
    assert_eq!(
        server
            .request(
                clients[1].clone(),
                "GET",
                "/api/packages/0.0.0/product.infz",
                &[]
            )
            .0,
        404
    );
    assert_eq!(
        server
            .request(
                clients[1].clone(),
                "GET",
                "/api/packages/repositories.inf",
                &[]
            )
            .1,
        b"5.5.1\n"
    );
    admin(
        path,
        &[
            "device",
            "disable",
            "--store",
            "devices.db",
            "--id",
            &ids[1],
        ],
    );
    assert_eq!(
        server
            .request(clients[1].clone(), "GET", "/api/packages/product.infz", &[])
            .0,
        403
    );
    assert_eq!(
        server
            .request(
                clients[1].clone(),
                "GET",
                "/api/packages/rt28d-compatible.apk",
                &[]
            )
            .0,
        403
    );
    println!(
        "unknown_device=403 spoofed_headers=401 disabled=403 membership_revoked=404 removed=404 invalid_paths_rejected=true wrong_pin_rejected=true missing_prerequisite_rejected=true oversized_rejected=true"
    );
}

#[test]
fn catalog_capacity_and_atomic_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let store = plugin::Store::init(&dir.path().join("catalog.db")).unwrap();
    let bytes = archive("AndroidManifest.xml");
    let icon = b"\x89PNG\r\n\x1a\nsynthetic";
    let mut meta = serde_json::json!({"repository":"5.5.1","channel":"alpha","package":"example.plugin","filename":"test.apk","name":"Test","version":"1.0","revision":1,"min_sdk":21,"description":"Test","tak_prerequisite":"com.atakmap.app@5.5.1.CIV","sha256":device::identity(&bytes)});
    for i in 0..128 {
        meta["filename"] = format!("test-{i}.apk").into();
        store.publish(&meta, &bytes, icon).unwrap();
    }
    store.publish(&meta, &bytes, icon).unwrap(); // replacing at capacity is allowed
    meta["filename"] = "excess.apk".into();
    assert!(store.publish(&meta, &bytes, icon).is_err());
    let db = rusqlite::Connection::open(dir.path().join("catalog.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM plugins", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        128
    );
    db.execute("DELETE FROM plugins", []).unwrap();
    db.execute(
        "INSERT INTO plugins VALUES('full.apk','alpha','5.5.1','{}',zeroblob(67108864),X'')",
        [],
    )
    .unwrap();
    assert!(store.publish(&meta, &bytes, icon).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM plugins", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
