//! Minimal mutual-TLS Cursor on Target (CoT) sender example.
//!
//! Connects to a Rusty TAK listener over mTLS, optionally negotiates TAK
//! Protocol v1 protobuf (`--tak-v1`), sends one CoT marker with ATAK-compatible
//! millisecond UTC `Z` timestamps, and waits for a session-local `t-x-c-t`
//! heartbeat echo before exiting.
//!
//! Run with:
//! ```sh
//! cargo run --locked --example cot_sender -- \
//!   --addr 127.0.0.1:8089 \
//!   --server-name localhost \
//!   --ca /path/to/server-ca.pem \
//!   --cert /path/to/client.pem \
//!   --key /path/to/client.key \
//!   --uid rust-example-01 \
//!   --callsign RUST-ALPHA \
//!   --lat 35.003 \
//!   --lon -109.992
//! ```

use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName},
};
use rusty_tak::{
    MAX_EVENT_BYTES,
    encoding::{Reader, to_protobuf},
    listener::crypto_provider,
    shared_point::zulu,
};
use std::{
    cell::RefCell,
    env,
    fs::File,
    io::{self, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process,
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Args {
    addr: String,
    server_name: String,
    ca: PathBuf,
    cert: PathBuf,
    key: PathBuf,
    uid: String,
    callsign: String,
    lat: f64,
    lon: f64,
    stale_secs: i64,
    tak_v1: bool,
}

fn usage() -> &'static str {
    "Usage: cot_sender --addr <host:port> --ca <pem> --cert <pem> --key <pem> [options]\n\
     \n\
     Options:\n\
       --addr <host:port>      Rusty TAK mTLS listener address (required)\n\
       --server-name <name>    TLS server name for verification (default: localhost)\n\
       --ca <path>             Server CA certificate PEM (required)\n\
       --cert <path>           Client certificate PEM (required)\n\
       --key <path>            Client private key PEM (required)\n\
       --uid <uid>             CoT event UID (default: rust-example-sender)\n\
       --callsign <callsign>   CoT contact callsign (default: RUST-EXAMPLE)\n\
       --lat <degrees>         Latitude in decimal degrees (default: 35.003)\n\
       --lon <degrees>         Longitude in decimal degrees (default: -109.992)\n\
       --stale-secs <seconds>  Stale offset in seconds (default: 300)\n\
       --tak-v1                Negotiate TAK Protocol v1 protobuf before sending\n\
       -h, --help              Show this help message"
}

fn parse_args() -> Result<Args, String> {
    let mut addr = None;
    let mut server_name = "localhost".to_owned();
    let mut ca = None;
    let mut cert = None;
    let mut key = None;
    let mut uid = "rust-example-sender".to_owned();
    let mut callsign = "RUST-EXAMPLE".to_owned();
    let mut lat = 35.003_f64;
    let mut lon = -109.992_f64;
    let mut stale_secs = 300_i64;
    let mut tak_v1 = false;

    let mut args = env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut next_val = |name: &str| -> Result<String, String> {
            args.next()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match flag.as_str() {
            "-h" | "--help" => {
                println!("{}", usage());
                process::exit(0);
            }
            "--addr" => addr = Some(next_val("--addr")?),
            "--server-name" => server_name = next_val("--server-name")?,
            "--ca" => ca = Some(PathBuf::from(next_val("--ca")?)),
            "--cert" => cert = Some(PathBuf::from(next_val("--cert")?)),
            "--key" => key = Some(PathBuf::from(next_val("--key")?)),
            "--uid" => uid = next_val("--uid")?,
            "--callsign" => callsign = next_val("--callsign")?,
            "--lat" => {
                lat = next_val("--lat")?
                    .parse()
                    .map_err(|e| format!("invalid --lat: {e}"))?;
            }
            "--lon" => {
                lon = next_val("--lon")?
                    .parse()
                    .map_err(|e| format!("invalid --lon: {e}"))?;
            }
            "--stale-secs" => {
                stale_secs = next_val("--stale-secs")?
                    .parse()
                    .map_err(|e| format!("invalid --stale-secs: {e}"))?;
            }
            "--tak-v1" => tak_v1 = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
        return Err("--lat must be between -90 and 90".into());
    }
    if !lon.is_finite() || !(-180.0..=180.0).contains(&lon) {
        return Err("--lon must be between -180 and 180".into());
    }
    if stale_secs <= 0 {
        return Err("--stale-secs must be greater than 0".into());
    }

    Ok(Args {
        addr: addr.ok_or("missing required --addr")?,
        server_name,
        ca: ca.ok_or("missing required --ca")?,
        cert: cert.ok_or("missing required --cert")?,
        key: key.ok_or("missing required --key")?,
        uid,
        callsign,
        lat,
        lon,
        stale_secs,
        tak_v1,
    })
}

fn load_certs(path: &Path) -> io::Result<Vec<CertificateDer<'static>>> {
    let file = File::open(path)?;
    let certs: Vec<_> =
        rustls_pemfile::certs(&mut BufReader::new(file)).collect::<io::Result<_>>()?;
    if certs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("no PEM certificates found in {}", path.display()),
        ));
    }
    Ok(certs)
}

fn load_key(path: &Path) -> io::Result<PrivateKeyDer<'static>> {
    let file = File::open(path)?;
    rustls_pemfile::private_key(&mut BufReader::new(file))?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("no PEM private key found in {}", path.display()),
        )
    })
}

fn build_tls_config(ca: &Path, cert: &Path, key: &Path) -> io::Result<ClientConfig> {
    let mut roots = RootCertStore::empty();
    for ca_cert in load_certs(ca)? {
        roots
            .add(ca_cert)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    }
    let client_certs = load_certs(cert)?;
    let client_key = load_key(key)?;
    ClientConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?
        .with_root_certificates(roots)
        .with_client_auth_cert(client_certs, client_key)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
}

/// Shared single-threaded wrapper so `encoding::Reader` retains buffered
/// read-ahead across the XML-to-protobuf switch while we write to the same TLS
/// stream.
#[derive(Clone)]
struct SharedTls(Rc<RefCell<StreamOwned<ClientConnection, TcpStream>>>);

impl Read for SharedTls {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.borrow_mut().read(buf)
    }
}

impl Write for SharedTls {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.borrow_mut().flush()
    }
}

fn escape_xml(value: &str) -> String {
    quick_xml::escape::escape(value).into_owned()
}

fn now_ms() -> io::Result<i64> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    i64::try_from(millis).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn build_marker_xml(args: &Args, now: &str, stale: &str) -> Vec<u8> {
    format!(
        "<event version=\"2.0\" uid=\"{}\" type=\"a-f-G\" time=\"{now}\" start=\"{now}\" stale=\"{stale}\" how=\"m-g\">\
         <point lat=\"{:.6}\" lon=\"{:.6}\" hae=\"0\" ce=\"0\" le=\"0\"/>\
         <detail><contact callsign=\"{}\"/></detail></event>",
        escape_xml(&args.uid),
        args.lat,
        args.lon,
        escape_xml(&args.callsign),
    )
    .into_bytes()
}

fn build_heartbeat_xml(uid: &str, now: &str, stale: &str) -> Vec<u8> {
    format!(
        "<event version=\"2.0\" uid=\"{}\" type=\"t-x-c-t\" time=\"{now}\" start=\"{now}\" stale=\"{stale}\" how=\"m-g\">\
         <point lat=\"0\" lon=\"0\" hae=\"0\" ce=\"9999999\" le=\"9999999\"/><detail/></event>",
        escape_xml(uid),
    )
    .into_bytes()
}

fn negotiate_tak_v1(
    reader: &mut Reader<SharedTls>,
    writer: &mut SharedTls,
    uid: &str,
    now: &str,
    stale: &str,
) -> io::Result<()> {
    // 1. Wait for the server's TakProtocolSupport version="1" announcement.
    loop {
        let Some(frame) = reader.next_event()? else {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "server closed before announcing TAK Protocol v1 support",
            ));
        };
        let text = std::str::from_utf8(&frame)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let doc = roxmltree::Document::parse(text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if doc.root_element().attribute("type") == Some("t-x-takp-v") {
            let supports_v1 = doc.descendants().any(|n| {
                n.has_tag_name("TakProtocolSupport") && n.attribute("version") == Some("1")
            });
            if !supports_v1 {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "server did not announce TAK Protocol v1 support",
                ));
            }
            break;
        }
    }

    // 2. Request version 1 over XML.
    let request = format!(
        "<event version=\"2.0\" uid=\"{}-takp\" type=\"t-x-takp-q\" time=\"{now}\" start=\"{now}\" stale=\"{stale}\" how=\"m-g\">\
         <point lat=\"0\" lon=\"0\" hae=\"0\" ce=\"999999\" le=\"999999\"/>\
         <detail><TakControl><TakRequest version=\"1\"/></TakControl></detail></event>",
        escape_xml(uid),
    );
    writer.write_all(request.as_bytes())?;
    writer.flush()?;

    // 3. Wait for TakResponse status="true" and switch the stream reader to protobuf.
    loop {
        let Some(frame) = reader.next_event()? else {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "server closed before confirming TAK Protocol v1",
            ));
        };
        let text = std::str::from_utf8(&frame)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let doc = roxmltree::Document::parse(text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if doc.root_element().attribute("type") == Some("t-x-takp-r") {
            let accepted = doc
                .descendants()
                .any(|n| n.has_tag_name("TakResponse") && n.attribute("status") == Some("true"));
            if !accepted {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "server rejected TAK Protocol v1 request",
                ));
            }
            reader.use_protobuf();
            return Ok(());
        }
    }
}

fn run(args: &Args) -> io::Result<()> {
    let config = Arc::new(build_tls_config(&args.ca, &args.cert, &args.key)?);
    let server_name = ServerName::try_from(args.server_name.clone())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let tcp = TcpStream::connect(&args.addr)?;
    tcp.set_read_timeout(Some(Duration::from_secs(10)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(10)))?;

    let conn = ClientConnection::new(config, server_name)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let shared = SharedTls(Rc::new(RefCell::new(StreamOwned::new(conn, tcp))));
    let mut reader = Reader::new(shared.clone(), MAX_EVENT_BYTES);
    let mut writer = shared;

    let started_ms = now_ms()?;
    let now = zulu(started_ms);
    let stale = zulu(started_ms + args.stale_secs * 1000);

    if args.tak_v1 {
        negotiate_tak_v1(&mut reader, &mut writer, &args.uid, &now, &stale)?;
    }

    let marker_xml = build_marker_xml(args, &now, &stale);
    let heartbeat_uid = format!("{}-ping", args.uid);
    let heartbeat_xml = build_heartbeat_xml(&heartbeat_uid, &now, &stale);

    if args.tak_v1 {
        writer.write_all(&to_protobuf(&marker_xml, MAX_EVENT_BYTES)?)?;
        writer.write_all(&to_protobuf(&heartbeat_xml, MAX_EVENT_BYTES)?)?;
    } else {
        writer.write_all(&marker_xml)?;
        writer.write_all(&heartbeat_xml)?;
    }
    writer.flush()?;

    // Wait for the server's session-local heartbeat echo so we know the marker
    // has been processed before closing the connection.
    loop {
        let Some(frame) = reader.next_event()? else {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "server closed before echoing heartbeat",
            ));
        };
        let text = std::str::from_utf8(&frame)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let doc = roxmltree::Document::parse(text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let root = doc.root_element();
        if root.attribute("type") == Some("t-x-c-t")
            && root.attribute("uid") == Some(heartbeat_uid.as_str())
        {
            let mode = if args.tak_v1 { "tak-v1" } else { "xml" };
            println!(
                "sent uid={} callsign={} lat={:.6} lon={:.6} stale={stale} encoding={mode}",
                args.uid, args.callsign, args.lat, args.lon
            );
            return Ok(());
        }
    }
}

fn main() {
    let args = match parse_args() {
        Ok(args) => args,
        Err(err) => {
            eprintln!("error: {err}\n\n{}", usage());
            process::exit(2);
        }
    };
    if let Err(err) = run(&args) {
        eprintln!("cot_sender failed: {err}");
        process::exit(1);
    }
}
