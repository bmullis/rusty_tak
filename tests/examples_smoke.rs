use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, KeyUsagePurpose,
};
use rusty_tak::{listener, monitor::Monitor, server};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

fn ca() -> (Certificate, Issuer<'static, KeyPair>) {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let key = KeyPair::generate().unwrap();
    (params.self_signed(&key).unwrap(), Issuer::new(params, key))
}

fn leaf(issuer: &Issuer<'_, KeyPair>, server: bool) -> (Certificate, KeyPair) {
    let mut params = CertificateParams::new(vec!["localhost".into()]).unwrap();
    params.extended_key_usages = vec![if server {
        ExtendedKeyUsagePurpose::ServerAuth
    } else {
        ExtendedKeyUsagePurpose::ClientAuth
    }];
    let key = KeyPair::generate().unwrap();
    (params.signed_by(&key, issuer).unwrap(), key)
}

fn example_binary(name: &str) -> PathBuf {
    static BUILT: OnceLock<()> = OnceLock::new();
    let exe = std::env::current_exe().unwrap();
    let profile_dir = exe.parent().unwrap().parent().unwrap();
    let path = profile_dir
        .join("examples")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    if !path.exists() {
        BUILT.get_or_init(|| {
            let status = Command::new(env!("CARGO"))
                .args([
                    "build",
                    "--locked",
                    "--example",
                    "cot_sender",
                    "--example",
                    "cot_listener",
                ])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .status()
                .expect("build rust examples");
            assert!(status.success(), "cargo build --examples failed");
        });
    }
    assert!(
        path.exists(),
        "expected compiled example at {}",
        path.display()
    );
    path
}

struct CertBundle {
    _dir: tempfile::TempDir,
    ca: PathBuf,
    server_cert: PathBuf,
    server_key: PathBuf,
    sender_cert: PathBuf,
    sender_key: PathBuf,
    listener_cert: PathBuf,
    listener_key: PathBuf,
}

impl CertBundle {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("rt-30-examples-")
            .tempdir()
            .unwrap();
        let (root, issuer) = ca();
        let (server_c, server_k) = leaf(&issuer, true);
        let (sender_c, sender_k) = leaf(&issuer, false);
        let (listener_c, listener_k) = leaf(&issuer, false);

        let write = |name: &str, contents: String| {
            let p = dir.path().join(name);
            fs::write(&p, contents).unwrap();
            p
        };

        Self {
            ca: write("ca.pem", root.pem()),
            server_cert: write("server.pem", server_c.pem()),
            server_key: write("server.key", server_k.serialize_pem()),
            sender_cert: write("sender.pem", sender_c.pem()),
            sender_key: write("sender.key", sender_k.serialize_pem()),
            listener_cert: write("listener.pem", listener_c.pem()),
            listener_key: write("listener.key", listener_k.serialize_pem()),
            _dir: dir,
        }
    }
}

fn is_millisecond_zulu(stamp: &str) -> bool {
    // Expected format: YYYY-MM-DDTHH:MM:SS.mmmZ (24 ASCII bytes)
    let b = stamp.as_bytes();
    b.len() == 24
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'.'
        && b[23] == b'Z'
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18, 20, 21, 22]
            .into_iter()
            .all(|i| b[i].is_ascii_digit())
}

fn parse_kv_line(line: &str) -> Vec<(&str, &str)> {
    line.split_whitespace()
        .filter_map(|part| part.split_once('='))
        .collect()
}

fn field<'a>(pairs: &[(&'a str, &'a str)], key: &str) -> &'a str {
    pairs
        .iter()
        .find_map(|(k, v)| (*k == key).then_some(*v))
        .unwrap_or_else(|| panic!("missing field {key} in {pairs:?}"))
}

fn run_round_trip(tak_v1: bool, uid: &str, callsign: &str, lat: &str, lon: &str) {
    let certs = CertBundle::new();
    let (tcp_listener, tls_config) = listener::bind(
        "127.0.0.1:0".parse().unwrap(),
        &certs.server_cert,
        &certs.server_key,
        &certs.ca,
    )
    .unwrap();
    let addr = tcp_listener.local_addr().unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let monitor = Monitor::default();
    let observed: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let server_stop = stop.clone();
    let server_monitor = monitor.clone();
    let server_observed = observed.clone();
    let limits = server::Limits {
        tak_v1,
        ..Default::default()
    };
    let server_thread = thread::spawn(move || {
        server::serve(
            server::ServeConfig::new(tcp_listener, tls_config, server_stop)
                .with_limits(limits)
                .with_monitor(server_monitor)
                .with_on_event(move |_, event| {
                    if let Ok(text) = std::str::from_utf8(event) {
                        server_observed.lock().unwrap().push(text.to_owned());
                    }
                }),
        )
        .unwrap();
    });

    let listener_bin = example_binary("cot_listener");
    let sender_bin = example_binary("cot_sender");

    let mut listener_cmd = Command::new(&listener_bin);
    listener_cmd
        .args(["--addr", &addr.to_string(), "--server-name", "localhost"])
        .args(["--ca", certs.ca.to_str().unwrap()])
        .args(["--cert", certs.listener_cert.to_str().unwrap()])
        .args(["--key", certs.listener_key.to_str().unwrap()])
        .args(["--count", "1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if tak_v1 {
        listener_cmd.arg("--tak-v1");
    }
    let mut listener_child = listener_cmd.spawn().expect("spawn cot_listener");

    // Wait for cot_listener to complete mTLS handshake (+ TAK v1 negotiation if enabled).
    let stderr = listener_child.stderr.take().unwrap();
    let mut stderr_lines = BufReader::new(stderr).lines();
    let ready_line = stderr_lines
        .next()
        .expect("cot_listener exited before reporting ready")
        .expect("read cot_listener stderr");
    assert!(
        ready_line.starts_with("listening "),
        "unexpected cot_listener stderr: {ready_line}"
    );

    // Ensure the server has registered the listener session before sending.
    let deadline = Instant::now() + Duration::from_secs(5);
    while monitor.snapshot().sessions < 1 {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for listener session"
        );
        thread::sleep(Duration::from_millis(10));
    }

    let mut sender_cmd = Command::new(&sender_bin);
    sender_cmd
        .args(["--addr", &addr.to_string(), "--server-name", "localhost"])
        .args(["--ca", certs.ca.to_str().unwrap()])
        .args(["--cert", certs.sender_cert.to_str().unwrap()])
        .args(["--key", certs.sender_key.to_str().unwrap()])
        .args(["--uid", uid, "--callsign", callsign])
        .args(["--lat", lat, "--lon", lon, "--stale-secs", "120"]);
    if tak_v1 {
        sender_cmd.arg("--tak-v1");
    }
    let sender_out = sender_cmd.output().expect("run cot_sender");
    assert!(
        sender_out.status.success(),
        "cot_sender failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&sender_out.stdout),
        String::from_utf8_lossy(&sender_out.stderr)
    );
    let sender_stdout = String::from_utf8(sender_out.stdout).unwrap();
    let sender_kv = parse_kv_line(sender_stdout.trim());
    assert_eq!(field(&sender_kv, "uid"), uid);
    assert_eq!(field(&sender_kv, "callsign"), callsign);
    assert_eq!(
        field(&sender_kv, "encoding"),
        if tak_v1 { "tak-v1" } else { "xml" }
    );
    assert!(
        is_millisecond_zulu(field(&sender_kv, "stale")),
        "expected millisecond UTC Z stale timestamp, got {}",
        field(&sender_kv, "stale")
    );

    let listener_out = listener_child
        .wait_with_output()
        .expect("wait for cot_listener");
    assert!(
        listener_out.status.success(),
        "cot_listener failed: status={:?}",
        listener_out.status
    );
    let listener_stdout = String::from_utf8(listener_out.stdout).unwrap();
    let lines: Vec<_> = listener_stdout.lines().collect();
    assert_eq!(
        lines.len(),
        1,
        "expected exactly 1 summary line, got: {lines:?}"
    );
    let kv = parse_kv_line(lines[0]);
    assert_eq!(field(&kv, "uid"), uid);
    assert_eq!(field(&kv, "type"), "a-f-G");
    assert_eq!(field(&kv, "callsign"), callsign);
    let got_lat: f64 = field(&kv, "lat").parse().unwrap();
    let got_lon: f64 = field(&kv, "lon").parse().unwrap();
    assert!((got_lat - lat.parse::<f64>().unwrap()).abs() < 1e-6);
    assert!((got_lon - lon.parse::<f64>().unwrap()).abs() < 1e-6);
    assert!(
        field(&kv, "stale").ends_with('Z'),
        "listener stale timestamp must end with Z: {}",
        field(&kv, "stale")
    );

    // Verify the server observed the marker event with valid UTC Z timestamps.
    let events = observed.lock().unwrap();
    let marker = events
        .iter()
        .find(|xml| xml.contains(&format!("uid=\"{uid}\"")))
        .expect("server did not observe marker event");
    let doc = roxmltree::Document::parse(marker).unwrap();
    let root = doc.root_element();
    assert_eq!(root.attribute("type"), Some("a-f-G"));
    if !tak_v1 {
        assert!(is_millisecond_zulu(root.attribute("time").unwrap()));
        assert!(is_millisecond_zulu(root.attribute("start").unwrap()));
        assert!(is_millisecond_zulu(root.attribute("stale").unwrap()));
    } else {
        assert!(root.attribute("time").unwrap().ends_with('Z'));
        assert!(root.attribute("start").unwrap().ends_with('Z'));
        assert!(root.attribute("stale").unwrap().ends_with('Z'));
    }

    stop.store(true, Ordering::Release);
    server_thread.join().unwrap();

    // Ensure temporary directory still existed through shutdown.
    let _ = Path::new(&certs.ca);
}

#[test]
fn xml_round_trip_between_cot_sender_and_cot_listener() {
    run_round_trip(false, "smoke-xml-01", "SMOKE-XML", "35.125", "-109.875");
}

#[test]
fn tak_v1_round_trip_between_cot_sender_and_cot_listener() {
    run_round_trip(true, "smoke-v1-01", "SMOKE-V1", "35.250", "-110.125");
}
