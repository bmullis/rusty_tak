//! Integration tests for RT-40 built-in `.mbtiles` offline tile serving:
//! TMS->XYZ row flip, PNG/JPEG/WebP/gzipped MVT `.pbf` headers, `Cache-Control: private, max-age=300`,
//! metadata sanitization, mTLS enforcement (`401`/`403`), invalid coords (`400`), missing tiles (`404`),
//! read-only/immutable mounts, oversized/corrupt runtime fail-closed (`503`), startup CLI guardrails,
//! and audit ring non-flooding without path leakage.

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer,
    KeyPair, KeyUsagePurpose,
};
use rusqlite::{Connection, params};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{PrivatePkcs8KeyDer, ServerName},
};
use rusty_tak::{audit, browser_map::BrowserMap, device, https, mbtiles::MbTiles};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, RwLock},
    thread,
    time::Duration,
};

static AUDIT_TEST_LOCK: RwLock<()> = RwLock::new(());

const PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

const SYNTHETIC_JPEG: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0xFF, 0xD9,
];

const SYNTHETIC_WEBP: &[u8] =
    b"RIFF\x18\x00\x00\x00WEBPVP8 \x0c\x00\x00\x00\x30\x01\x00\x9d\x01\x2a\x01\x00\x01\x00\x00\x00";

/// Minimal valid gzip-wrapped synthetic MVT bytes (`0x1f 0x8b ...`).
const SYNTHETIC_GZIP_PBF: &[u8] = &[
    0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0xff, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00,
];

const SYNTHETIC_RAW_PBF: &[u8] = &[0x1a, 0x05, 0x77, 0x61, 0x74, 0x65, 0x72];

struct Fixture {
    dir: tempfile::TempDir,
    root: Certificate,
    issuer: Issuer<'static, KeyPair>,
    store: device::Store,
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

fn create_mbtiles(
    path: &Path,
    metadata: &[(&str, &str)],
    tiles: &[(i64, i64, i64, &[u8])],
    wal_mode: bool,
) {
    let conn = Connection::open(path).unwrap();
    if wal_mode {
        let _: String = conn
            .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
            .unwrap();
    }
    conn.execute_batch(
        "CREATE TABLE metadata (name TEXT, value TEXT);
         CREATE TABLE tiles (zoom_level INTEGER, tile_column INTEGER, tile_row INTEGER, tile_data BLOB);
         CREATE UNIQUE INDEX tile_index ON tiles (zoom_level, tile_column, tile_row);",
    )
    .unwrap();
    for (k, v) in metadata {
        conn.execute(
            "INSERT INTO metadata (name, value) VALUES (?1, ?2)",
            params![k, v],
        )
        .unwrap();
    }
    for (z, x, tms_y, data) in tiles {
        conn.execute(
            "INSERT INTO tiles (zoom_level, tile_column, tile_row, tile_data) VALUES (?1, ?2, ?3, ?4)",
            params![z, x, tms_y, data],
        )
        .unwrap();
    }
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let key = KeyPair::generate().unwrap();
        let root = params.self_signed(&key).unwrap();
        let issuer = Issuer::new(params, key);
        let (cert, key) = leaf(&issuer, true);
        fs::write(dir.path().join("server.pem"), cert.pem()).unwrap();
        fs::write(dir.path().join("key.pem"), key.serialize_pem()).unwrap();
        fs::write(dir.path().join("ca.pem"), root.pem()).unwrap();
        let store = device::Store::init(&dir.path().join("devices.sqlite")).unwrap();

        let assets = dir.path().join("assets");
        fs::create_dir_all(assets.join("assets")).unwrap();
        fs::write(
            assets.join("index.html"),
            "<!doctype html><title>map</title>",
        )
        .unwrap();
        fs::write(assets.join("assets/app.js"), "console.log('ok')").unwrap();
        fs::write(assets.join("assets/app.css"), "body{}").unwrap();

        Self {
            dir,
            root,
            issuer,
            store,
        }
    }

    fn identity(&self, name: &str, register: bool) -> (Certificate, KeyPair, Option<String>) {
        let (cert, key) = leaf(&self.issuer, false);
        let path = self.dir.path().join(format!("{name}.pem"));
        fs::write(&path, cert.pem()).unwrap();
        let id = register.then(|| self.store.create(&path).unwrap());
        (cert, key, id)
    }

    fn client_config(
        &self,
        identity: Option<&(Certificate, KeyPair, Option<String>)>,
    ) -> Arc<ClientConfig> {
        let mut roots = RootCertStore::empty();
        roots.add(self.root.der().clone()).unwrap();
        let builder = ClientConfig::builder_with_provider(rusty_tak::listener::crypto_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots);
        let config = match identity {
            Some((cert, key, _)) => builder
                .with_client_auth_cert(
                    vec![cert.der().clone()],
                    PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
                )
                .unwrap(),
            None => builder.with_no_client_auth(),
        };
        Arc::new(config)
    }

    fn start_map(&self, mbtiles: Option<Arc<MbTiles>>) -> SocketAddr {
        let map = Arc::new(
            BrowserMap::open(
                rusty_tak::store_registry::StoreRegistry::from_devices(self.store.clone())
                    .with_mbtiles(mbtiles),
                &self.dir.path().join("assets"),
                None,
                None,
            )
            .unwrap(),
        );
        let (listener, tls) = https::bind(
            "127.0.0.1:0".parse().unwrap(),
            &self.dir.path().join("server.pem"),
            &self.dir.path().join("key.pem"),
            &self.dir.path().join("ca.pem"),
        )
        .unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let _ = https::serve_with_options(
                listener,
                tls,
                https::Options::browser_map(),
                move |req| map.handle(req),
            );
        });
        address
    }
}

struct Client {
    stream: StreamOwned<ClientConnection, TcpStream>,
    buf: Vec<u8>,
}

impl Client {
    fn connect(address: SocketAddr, config: Arc<ClientConfig>) -> Self {
        let socket = TcpStream::connect(address).unwrap();
        socket.set_nodelay(true).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let conn =
            ClientConnection::new(config, ServerName::try_from("localhost").unwrap()).unwrap();
        Self {
            stream: StreamOwned::new(conn, socket),
            buf: Vec::new(),
        }
    }

    fn get(&mut self, target: &str) -> (u16, String, Vec<u8>) {
        let raw = format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        self.stream.write_all(raw.as_bytes()).unwrap();
        self.stream.flush().unwrap();
        let header_end = loop {
            if let Some(pos) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            let mut chunk = [0u8; 4096];
            let n = self.stream.read(&mut chunk).unwrap();
            assert!(n > 0, "unexpected EOF while reading response headers");
            self.buf.extend_from_slice(&chunk[..n]);
        };
        let head = std::str::from_utf8(&self.buf[..header_end - 4])
            .unwrap()
            .to_owned();
        let status: u16 = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let content_length: usize = head
            .lines()
            .skip(1)
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().ok())
                    .flatten()
            })
            .unwrap_or(0);
        self.buf.drain(..header_end);
        while self.buf.len() < content_length {
            let mut chunk = [0u8; 4096];
            let n = self.stream.read(&mut chunk).unwrap();
            assert!(n > 0, "unexpected EOF while reading response body");
            self.buf.extend_from_slice(&chunk[..n]);
        }
        let body: Vec<u8> = self.buf.drain(..content_length).collect();
        (status, head, body)
    }
}

fn header_values(head: &str, target: &str) -> Vec<String> {
    head.lines()
        .skip(1)
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case(target)
                .then(|| value.trim().to_owned())
        })
        .collect()
}

#[test]
fn mbtiles_serves_raster_formats_flips_tms_enforces_mtls_and_bounds() {
    let _guard = AUDIT_TEST_LOCK.read().unwrap();
    let fixture = Fixture::new();
    let viewer = fixture.identity("viewer", true);
    let unregistered = fixture.identity("unregistered", false);

    // Zoom 12: XYZ (789, 1606) => TMS row = (1 << 12) - 1 - 1606 = 2489
    let z = 12i64;
    let x = 789i64;
    let xyz_y = 1606i64;
    let tms_y = (1i64 << z) - 1 - xyz_y;
    assert_ne!(xyz_y, tms_y);

    let archive_path = fixture.dir.path().join("exercise-raster.mbtiles");
    create_mbtiles(
        &archive_path,
        &[
            ("name", "  <b>Exercise</b> Topo  "),
            ("format", "png"),
            ("bounds", "-110.02,34.98,-109.97,35.02"),
            ("center", "-109.995,35.0,12"),
            ("minzoom", "10"),
            ("maxzoom", "14"),
            (
                "attribution",
                r#"<a href="javascript:alert(1)">USGS Topo</a> <script>alert(2)</script> Public Domain"#,
            ),
            ("description", "Offline <i>DDIL</i> chart"),
        ],
        &[
            (z, x, tms_y, PIXEL_PNG),
            (z, x + 1, tms_y, SYNTHETIC_JPEG),
            (z, x + 2, tms_y, SYNTHETIC_WEBP),
        ],
        false,
    );

    let mbtiles = Arc::new(MbTiles::open(&archive_path).unwrap());
    let address = fixture.start_map(Some(mbtiles));

    // mTLS enforcement: no client cert => 401; unregistered cert => 403
    for path in ["/map/tiles/12/789/1606.png", "/map/tiles/metadata.json"] {
        let mut anon = Client::connect(address, fixture.client_config(None));
        let (status, _, _) = anon.get(path);
        assert_eq!(status, 401, "expected 401 for unauthenticated {path}");

        let mut unreg = Client::connect(address, fixture.client_config(Some(&unregistered)));
        let (status, _, _) = unreg.get(path);
        assert_eq!(status, 403, "expected 403 for unregistered {path}");
    }

    let mut client = Client::connect(address, fixture.client_config(Some(&viewer)));

    // Authenticated metadata endpoint & /map/api/tracks expose sanitized plain-text metadata
    let (status, head, body) = client.get("/map/tiles/metadata.json");
    assert_eq!(status, 200);
    assert_eq!(header_values(&head, "cache-control"), vec!["no-store"]);
    let meta: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(meta["name"], "Exercise Topo");
    assert_eq!(meta["format"], "png");
    assert_eq!(meta["tileType"], "raster");
    assert_eq!(meta["source"], "mbtiles");
    assert_eq!(meta["tiles"], "/map/tiles/{z}/{x}/{y}.png");
    assert_eq!(meta["minzoom"], 10);
    assert_eq!(meta["maxzoom"], 14);
    assert_eq!(meta["attribution"], "USGS Topo Public Domain");
    assert!(!meta["attribution"].as_str().unwrap().contains('<'));
    assert_eq!(meta["description"], "Offline DDIL chart");

    let (status, _, tracks_body) = client.get("/map/api/tracks");
    assert_eq!(status, 200);
    let tracks: Value = serde_json::from_slice(&tracks_body).unwrap();
    assert_eq!(tracks["basemap"], meta);

    // TMS->XYZ flip: both extensionless and .png succeed with private cache header
    for path in ["/map/tiles/12/789/1606", "/map/tiles/12/789/1606.png"] {
        let (status, head, body) = client.get(path);
        assert_eq!(status, 200, "failed {path}");
        assert_eq!(body, PIXEL_PNG);
        assert_eq!(header_values(&head, "content-type"), vec!["image/png"]);
        assert_eq!(
            header_values(&head, "cache-control"),
            vec!["private, max-age=300"]
        );
        assert!(header_values(&head, "content-encoding").is_empty());
        assert!(header_values(&head, "access-control-allow-origin").is_empty());
    }

    // Requesting the un-flipped TMS row returns 404
    let (status, _, _) = client.get(&format!("/map/tiles/{z}/{x}/{tms_y}.png"));
    assert_eq!(status, 404);

    // JPEG and WebP magic-byte detection
    let (status, head, body) = client.get("/map/tiles/12/790/1606.jpg");
    assert_eq!(status, 200);
    assert_eq!(body, SYNTHETIC_JPEG);
    assert_eq!(header_values(&head, "content-type"), vec!["image/jpeg"]);
    assert_eq!(
        header_values(&head, "cache-control"),
        vec!["private, max-age=300"]
    );

    let (status, head, body) = client.get("/map/tiles/12/791/1606.webp");
    assert_eq!(status, 200);
    assert_eq!(body, SYNTHETIC_WEBP);
    assert_eq!(header_values(&head, "content-type"), vec!["image/webp"]);

    // Missing tile => 404
    let (status, head, _) = client.get("/map/tiles/12/789/1607.png");
    assert_eq!(status, 404);
    assert_eq!(header_values(&head, "cache-control"), vec!["no-store"]);

    // Invalid coords / zoom overflow => 400 (note 400 closes keep-alive connection)
    for bad in [
        "/map/tiles/23/0/0",
        "/map/tiles/99/0/0.png",
        "/map/tiles/0/1/0",
        "/map/tiles/12/4096/1606.png",
        "/map/tiles/12/789/4096.png",
        "/map/tiles/12/789/1606.svg",
        "/map/tiles/12/../1606.png",
    ] {
        let mut c = Client::connect(address, fixture.client_config(Some(&viewer)));
        let (status, _, _) = c.get(bad);
        assert_eq!(status, 400, "expected 400 for {bad}");
    }

    // Disabling the device immediately enforces 403
    fixture.store.disable(viewer.2.as_deref().unwrap()).unwrap();
    let mut disabled = Client::connect(address, fixture.client_config(Some(&viewer)));
    let (status, _, _) = disabled.get("/map/tiles/12/789/1606.png");
    assert_eq!(status, 403);
}

#[test]
fn mbtiles_serves_gzipped_and_uncompressed_vector_pbf_tiles() {
    let _guard = AUDIT_TEST_LOCK.read().unwrap();
    let fixture = Fixture::new();
    let viewer = fixture.identity("viewer", true);
    let archive_path = fixture.dir.path().join("vector.mbtiles");

    let tms_y0 = (1i64 << 2) - 1 - 1; // z=2, xyz_y=1 => tms_y=2
    let tms_y1 = (1i64 << 2) - 1 - 2; // z=2, xyz_y=2 => tms_y=1
    create_mbtiles(
        &archive_path,
        &[
            ("name", "Offline Vector Streets"),
            ("format", "pbf"),
            ("minzoom", "0"),
            ("maxzoom", "14"),
        ],
        &[
            (2, 1, tms_y0, SYNTHETIC_GZIP_PBF),
            (2, 1, tms_y1, SYNTHETIC_RAW_PBF),
        ],
        false,
    );

    let mbtiles = Arc::new(MbTiles::open(&archive_path).unwrap());
    let address = fixture.start_map(Some(mbtiles));
    let mut client = Client::connect(address, fixture.client_config(Some(&viewer)));

    let (status, _, body) = client.get("/map/tiles/metadata.json");
    assert_eq!(status, 200);
    let meta: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(meta["format"], "pbf");
    assert_eq!(meta["tileType"], "vector");
    assert_eq!(meta["tiles"], "/map/tiles/{z}/{x}/{y}.pbf");

    // Gzipped MVT emits Content-Encoding: gzip
    let (status, head, body) = client.get("/map/tiles/2/1/1.pbf");
    assert_eq!(status, 200);
    assert_eq!(body, SYNTHETIC_GZIP_PBF);
    assert_eq!(
        header_values(&head, "content-type"),
        vec!["application/vnd.mapbox-vector-tile"]
    );
    assert_eq!(header_values(&head, "content-encoding"), vec!["gzip"]);
    assert_eq!(
        header_values(&head, "cache-control"),
        vec!["private, max-age=300"]
    );

    // Uncompressed MVT omits Content-Encoding
    let (status, head, body) = client.get("/map/tiles/2/1/2");
    assert_eq!(status, 200);
    assert_eq!(body, SYNTHETIC_RAW_PBF);
    assert_eq!(
        header_values(&head, "content-type"),
        vec!["application/vnd.mapbox-vector-tile"]
    );
    assert!(header_values(&head, "content-encoding").is_empty());
}

#[test]
fn mbtiles_fails_closed_at_runtime_and_bounds_tile_size_without_flooding_audit_ring() {
    let _guard = AUDIT_TEST_LOCK.write().unwrap();
    let fixture = Fixture::new();
    let viewer = fixture.identity("viewer", true);
    let archive_path = fixture.dir.path().join("secret-host-path-marker.mbtiles");

    let oversized = vec![0x89u8; rusty_tak::mbtiles::MAX_TILE_BYTES + 16];
    let tms_y_ok = (1i64 << 4) - 1 - 5;
    let tms_y_big = (1i64 << 4) - 1 - 6;
    create_mbtiles(
        &archive_path,
        &[("name", "Bounded Archive"), ("format", "png")],
        &[(4, 3, tms_y_ok, PIXEL_PNG), (4, 3, tms_y_big, &oversized)],
        false,
    );

    let mbtiles = Arc::new(MbTiles::open(&archive_path).unwrap());
    let address = fixture.start_map(Some(mbtiles));

    let before_ring = audit::recent(audit::Filter {
        event: Some("mbtiles_store"),
        outcome: None,
        actor: None,
        limit: 500,
    });
    assert!(
        before_ring
            .entries
            .iter()
            .any(|e| e.outcome == "configured" && e.actor == "server"),
        "expected configured audit entry"
    );
    let seq_before_fetches = audit::recent(audit::Filter {
        event: None,
        outcome: None,
        actor: None,
        limit: 1,
    })
    .entries
    .first()
    .map(|e| e.seq)
    .unwrap_or(0);

    // Fetch 600 tiles (> 500 audit ring capacity): must NEVER flood audit ring
    for batch in 0..2 {
        let mut client = Client::connect(address, fixture.client_config(Some(&viewer)));
        for _ in 0..300 {
            let (status, _, body) = client.get("/map/tiles/4/3/5.png");
            assert_eq!(status, 200, "batch {batch} tile fetch failed");
            assert_eq!(body, PIXEL_PNG);
        }
    }

    let mbtiles_after_fetches = audit::recent(audit::Filter {
        event: Some("mbtiles_store"),
        outcome: None,
        actor: None,
        limit: 500,
    });
    assert_eq!(
        mbtiles_after_fetches.entries.len(),
        before_ring.entries.len(),
        "tile fetches must not emit audit_v1 records"
    );
    let newest_mbtiles_seq = mbtiles_after_fetches
        .entries
        .first()
        .map(|e| e.seq)
        .unwrap_or(0);
    assert!(newest_mbtiles_seq <= seq_before_fetches);

    // Oversized tile (> 4 MiB) returns 503
    let mut client = Client::connect(address, fixture.client_config(Some(&viewer)));
    let (status, _, _) = client.get("/map/tiles/4/3/6.png");
    assert_eq!(status, 503);

    // Corrupt archive at runtime => subsequent requests fail closed with 503
    fs::write(&archive_path, b"corrupted-not-sqlite-header").unwrap();
    for _ in 0..5 {
        let mut c = Client::connect(address, fixture.client_config(Some(&viewer)));
        let (status, _, _) = c.get("/map/tiles/4/3/5.png");
        assert_eq!(status, 503);
    }

    // Deleted archive at runtime => 503
    fs::remove_file(&archive_path).unwrap();
    let mut c = Client::connect(address, fixture.client_config(Some(&viewer)));
    let (status, _, _) = c.get("/map/tiles/4/3/5.png");
    assert_eq!(status, 503);

    // Verify zero host path leakage in all mbtiles_store audit entries, and unavailable did not spam
    let after_fail = audit::recent(audit::Filter {
        event: Some("mbtiles_store"),
        outcome: None,
        actor: None,
        limit: 500,
    });
    assert!(
        after_fail
            .entries
            .iter()
            .any(|e| e.outcome == "unavailable" && e.actor == "server")
    );
    let unavailable_delta = after_fail
        .entries
        .iter()
        .filter(|e| e.outcome == "unavailable")
        .count()
        - before_ring
            .entries
            .iter()
            .filter(|e| e.outcome == "unavailable")
            .count();
    assert_eq!(
        unavailable_delta, 1,
        "repeated 503s while degraded must not flood the audit ring"
    );
    for entry in &after_fail.entries {
        assert!(!entry.identity.contains("secret-host-path-marker"));
        assert!(!entry.identity.contains('/'));
        assert!(!entry.session.contains("secret-host-path-marker"));
    }
}

#[cfg(unix)]
#[test]
fn mbtiles_supports_readonly_immutable_mount_even_for_wal_archive() {
    use std::os::unix::fs::PermissionsExt;

    let _guard = AUDIT_TEST_LOCK.read().unwrap();
    let fixture = Fixture::new();
    let ro_dir = fixture.dir.path().join("ro-mount");
    fs::create_dir_all(&ro_dir).unwrap();
    let archive_path = ro_dir.join("wal-immutable.mbtiles");
    create_mbtiles(
        &archive_path,
        &[("name", "Read-Only Volume"), ("format", "png")],
        &[(0, 0, 0, PIXEL_PNG)],
        true,
    );
    // Remove WAL/SHM sidecars if present and make file + directory read-only to simulate `:ro` mount
    let _ = fs::remove_file(ro_dir.join("wal-immutable.mbtiles-wal"));
    let _ = fs::remove_file(ro_dir.join("wal-immutable.mbtiles-shm"));
    fs::set_permissions(&archive_path, fs::Permissions::from_mode(0o444)).unwrap();
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();

    let result = MbTiles::open(&archive_path).and_then(|store| {
        let tile = store
            .get_tile(0, 0, 0)
            .map_err(|e| std::io::Error::other(format!("{e:?}")))?;
        Ok(tile)
    });

    // Restore write permissions so TempDir cleanup always succeeds
    let _ = fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755));
    let _ = fs::set_permissions(&archive_path, fs::Permissions::from_mode(0o644));

    let tile = result.expect("read-only/immutable WAL .mbtiles should open and serve tiles");
    assert_eq!(tile.data, PIXEL_PNG);
    assert_eq!(tile.content_type, "image/png");
}

#[test]
fn mbtiles_startup_validation_and_cli_conflicts_fail_closed() {
    let _guard = AUDIT_TEST_LOCK.read().unwrap();
    let fixture = Fixture::new();

    // Missing file
    assert!(MbTiles::open(&fixture.dir.path().join("missing.mbtiles")).is_err());

    // Corrupt non-SQLite file
    let corrupt = fixture.dir.path().join("corrupt.mbtiles");
    fs::write(&corrupt, b"not a sqlite database").unwrap();
    assert!(MbTiles::open(&corrupt).is_err());

    // Missing tiles table
    let no_tiles = fixture.dir.path().join("no-tiles.mbtiles");
    {
        let conn = Connection::open(&no_tiles).unwrap();
        conn.execute_batch(
            "CREATE TABLE metadata (name TEXT, value TEXT);
             INSERT INTO metadata VALUES ('format', 'png');",
        )
        .unwrap();
    }
    assert!(MbTiles::open(&no_tiles).is_err());

    // Unsupported format
    let bad_fmt = fixture.dir.path().join("bad-format.mbtiles");
    create_mbtiles(&bad_fmt, &[("format", "svg")], &[], false);
    assert!(MbTiles::open(&bad_fmt).is_err());

    // Invalid minzoom > maxzoom
    let bad_zoom = fixture.dir.path().join("bad-zoom.mbtiles");
    create_mbtiles(
        &bad_zoom,
        &[("format", "png"), ("minzoom", "12"), ("maxzoom", "10")],
        &[],
        false,
    );
    assert!(MbTiles::open(&bad_zoom).is_err());

    // Valid archive for CLI conflict tests
    let valid = fixture.dir.path().join("valid.mbtiles");
    create_mbtiles(&valid, &[("format", "png")], &[(0, 0, 0, PIXEL_PNG)], false);

    let bin = PathBuf::from(env!("CARGO_BIN_EXE_rusty-tak"));
    let base_args = [
        "--bind".to_owned(),
        "127.0.0.1:0".to_owned(),
        "--cert".to_owned(),
        fixture
            .dir
            .path()
            .join("server.pem")
            .to_string_lossy()
            .into(),
        "--key".to_owned(),
        fixture.dir.path().join("key.pem").to_string_lossy().into(),
        "--client-ca".to_owned(),
        fixture.dir.path().join("ca.pem").to_string_lossy().into(),
        "--device-store".to_owned(),
        fixture
            .dir
            .path()
            .join("devices.sqlite")
            .to_string_lossy()
            .into(),
    ];

    // --map-mbtiles without --map-bind / --map-assets fails closed
    let out = Command::new(&bin)
        .args(&base_args)
        .args(["--map-mbtiles", &valid.to_string_lossy()])
        .output()
        .unwrap();
    assert!(!out.status.success());

    // --map-mbtiles combined with --map-tiles fails closed
    let out = Command::new(&bin)
        .args(&base_args)
        .args([
            "--map-bind",
            "127.0.0.1:0",
            "--map-assets",
            &fixture.dir.path().join("assets").to_string_lossy(),
            "--map-mbtiles",
            &valid.to_string_lossy(),
            "--map-tiles",
            "https://tiles.example.test/{z}/{x}/{y}.png",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());

    // --map-mbtiles combined with --map-basemap fails closed
    let out = Command::new(&bin)
        .args(&base_args)
        .args([
            "--map-bind",
            "127.0.0.1:0",
            "--map-assets",
            &fixture.dir.path().join("assets").to_string_lossy(),
            "--map-mbtiles",
            &valid.to_string_lossy(),
            "--map-basemap",
            &fixture.dir.path().to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());

    // Unconfigured map returns 404 for /map/tiles/*
    let viewer = fixture.identity("viewer", true);
    let addr = fixture.start_map(None);
    let mut client = Client::connect(addr, fixture.client_config(Some(&viewer)));
    assert_eq!(client.get("/map/tiles/metadata.json").0, 404);
    assert_eq!(client.get("/map/tiles/0/0/0.png").0, 404);
}
