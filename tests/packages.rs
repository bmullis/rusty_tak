use rusty_tak::{channel, device, package};
use std::{
    io::{self, Read},
    path::Path,
};

const ZIP: &[u8] = include_bytes!("fixtures/rt11.zip");
const TYPE: &str = "multipart/form-data; boundary=rt11-boundary";

fn multipart(bytes: &[u8]) -> Vec<u8> {
    let mut body=b"--rt11-boundary\r\nContent-Disposition: form-data; name=\"assetfile\"; filename=\"rt11.zip\"\r\nContent-Type: application/zip\r\n\r\n".to_vec();
    body.extend(bytes);
    body.extend(b"\r\n--rt11-boundary--\r\n");
    body
}
fn call(
    path: &Path,
    leaf: Option<&[u8]>,
    method: &str,
    target: &str,
    bytes: &[u8],
) -> package::Response {
    package::Store::open(&path.join("packages.db"))
        .unwrap()
        .handle(
            &device::Store::open(&path.join("devices.db")).unwrap(),
            leaf,
            "https://localhost:8443",
            package::Request {
                method,
                target,
                content_type: TYPE,
                content_length: bytes.len(),
                body: &mut &bytes[..],
            },
        )
}
fn membership(path: &Path, leaf: &[u8], name: &str, mode: &str) {
    channel::command(&[
        "set".into(),
        "--store".into(),
        path.join("devices.db").to_str().unwrap().into(),
        "--name".into(),
        name.into(),
        "--id".into(),
        device::identity(leaf),
        "--mode".into(),
        mode.into(),
    ])
    .unwrap();
}
fn setup(path: &Path) -> Vec<Vec<u8>> {
    let devices = device::Store::init(&path.join("devices.db")).unwrap();
    package::Store::init(&path.join("packages.db")).unwrap();
    let mut leaves = Vec::new();
    for name in ["sender", "recipient", "outside"] {
        let cert = rcgen::generate_simple_self_signed(vec![name.into()])
            .unwrap()
            .cert;
        let file = path.join(format!("{name}.pem"));
        std::fs::write(&file, cert.pem()).unwrap();
        devices.create(&file).unwrap();
        leaves.push(cert.der().to_vec());
    }
    for name in ["alpha", "beta"] {
        channel::command(&[
            "create".into(),
            "--store".into(),
            path.join("devices.db").to_str().unwrap().into(),
            "--name".into(),
            name.into(),
        ])
        .unwrap();
    }
    membership(path, &leaves[0], "alpha", "send");
    membership(path, &leaves[1], "alpha", "receive");
    membership(path, &leaves[2], "beta", "both");
    leaves
}

#[test]
fn packages_persist_with_directional_authorization_and_atomic_uploads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let leaves = setup(path);
    let hash = device::identity(ZIP);
    let content = format!("/Marti/sync/content?hash={hash}");
    let metadata = format!("/Marti/api/sync/metadata/{hash}/tool");
    let upload = "/Marti/sync/missionupload?channel=alpha&creatorUid=synthetic";
    let bytes = multipart(ZIP);
    assert_eq!(call(path, None, "POST", upload, &bytes).status, 401);
    assert_eq!(
        call(path, Some(&leaves[1]), "POST", upload, &bytes).status,
        403
    );
    assert_eq!(
        call(
            path,
            Some(&leaves[0]),
            "POST",
            "/Marti/sync/missionupload?channel=alpha&hash=wrong",
            &bytes
        )
        .status,
        400
    );
    let response = call(path, Some(&leaves[0]), "POST", upload, &bytes);
    assert_eq!(response.status, 200);
    assert_eq!(
        String::from_utf8(response.body).unwrap(),
        format!("https://localhost:8443{metadata}")
    );
    assert_eq!(
        call(path, Some(&leaves[0]), "POST", upload, &bytes).status,
        409
    );
    assert_eq!(
        call(path, Some(&leaves[0]), "GET", &content, &[]).status,
        404
    );
    let response = call(path, Some(&leaves[1]), "GET", &content, &[]);
    assert_eq!(response.status, 200);
    assert_eq!(response.body, ZIP);
    assert_eq!(device::identity(&response.body), hash);
    assert_eq!(
        call(path, Some(&leaves[1]), "GET", &metadata, &[]).body,
        ZIP
    );
    assert_eq!(
        call(path, Some(&leaves[1]), "HEAD", &content, &[]).status,
        200
    );
    assert_eq!(
        call(path, Some(&leaves[1]), "PUT", &metadata, b"unauthorized").status,
        404
    );
    assert_eq!(
        call(path, Some(&leaves[0]), "PUT", &metadata, b"missionpackage").status,
        200
    );
    let search = "/Marti/api/sync/search";
    let listed: serde_json::Value =
        serde_json::from_slice(&call(path, Some(&leaves[1]), "GET", search, &[]).body).unwrap();
    assert_eq!(listed["data"][0]["hash"], hash);
    assert_eq!(
        listed["data"][0]["keywords"],
        serde_json::json!(["missionpackage"])
    );
    for target in [&content, &metadata] {
        assert_eq!(call(path, Some(&leaves[2]), "GET", target, &[]).status, 404);
    }
    let hidden: serde_json::Value =
        serde_json::from_slice(&call(path, Some(&leaves[2]), "GET", search, &[]).body).unwrap();
    assert_eq!(hidden["data"], serde_json::json!([]));
    // A separate process opens the durable artifacts after all API handles close.
    std::fs::write(path.join("recipient.der"), &leaves[1]).unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "restart_reader", "--nocapture"])
        .env("RT11_RESTART_PATH", path)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{} {}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    membership(path, &leaves[1], "alpha", "none");
    assert_eq!(
        call(path, Some(&leaves[1]), "GET", &content, &[]).status,
        404
    );
    device::Store::open(&path.join("devices.db"))
        .unwrap()
        .disable(&device::identity(&leaves[0]))
        .unwrap();
    assert_eq!(
        call(path, Some(&leaves[0]), "PUT", &metadata, b"changed").status,
        403
    );
}

#[test]
fn restart_reader() {
    let Some(path) = std::env::var_os("RT11_RESTART_PATH") else {
        return;
    };
    let path = Path::new(&path);
    let leaf = std::fs::read(path.join("recipient.der")).unwrap();
    let response = call(
        path,
        Some(&leaf),
        "GET",
        &format!("/Marti/sync/content?hash={}", device::identity(ZIP)),
        &[],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.body, ZIP);
}

#[test]
fn interrupted_oversize_and_malformed_uploads_never_publish() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let leaves = setup(path);
    let store = package::Store::open(&path.join("packages.db")).unwrap();
    let devices = device::Store::open(&path.join("devices.db")).unwrap();
    let target = "/Marti/sync/missionupload?channel=alpha";
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "interrupted",
            ))
        }
    }
    for (length, status) in [(100, 400), (package::MAX_REQUEST_BYTES + 1, 413)] {
        let response = store.handle(
            &devices,
            Some(&leaves[0]),
            "https://localhost",
            package::Request {
                method: "POST",
                target,
                content_type: TYPE,
                content_length: length,
                body: &mut Broken,
            },
        );
        assert_eq!(response.status, status);
    }
    let mut truncated = multipart(ZIP);
    truncated.truncate(truncated.len() - 5);
    assert_eq!(
        call(path, Some(&leaves[0]), "POST", target, &truncated).status,
        400
    );
    assert_eq!(
        call(
            path,
            Some(&leaves[0]),
            "POST",
            target,
            &multipart(&vec![0; package::MAX_PACKAGE_BYTES + 1])
        )
        .status,
        413
    );
    let hidden: serde_json::Value = serde_json::from_slice(
        &call(path, Some(&leaves[1]), "GET", "/Marti/api/sync/search", &[]).body,
    )
    .unwrap();
    assert_eq!(hidden["data"], serde_json::json!([]));
    // Storage failures fail closed and must not create a replacement database.
    std::fs::remove_file(path.join("packages.db")).unwrap();
    assert_eq!(
        store
            .handle(
                &devices,
                Some(&leaves[1]),
                "https://localhost",
                package::Request {
                    method: "GET",
                    target: "/Marti/api/sync/search",
                    content_type: "",
                    content_length: 0,
                    body: &mut io::empty()
                }
            )
            .status,
        503
    );
    assert!(!path.join("packages.db").exists());
}
