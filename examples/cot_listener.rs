//! Minimal mutual-TLS Cursor on Target (CoT) listener example.
//!
//! Connects to a Rusty TAK listener over mTLS, optionally negotiates TAK
//! Protocol v1 protobuf (`--tak-v1`), decodes incoming XML or protobuf CoT
//! events with `rusty_tak::encoding::Reader`, and prints one summary line per
//! event. Pass `--count N` to exit cleanly after receiving `N` events.
//!
//! Run with:
//! ```sh
//! cargo run --locked --example cot_listener -- \
//!   --addr 127.0.0.1:8089 \
//!   --server-name localhost \
//!   --ca /path/to/server-ca.pem \
//!   --cert /path/to/client.pem \
//!   --key /path/to/client.key \
//!   --count 1
//! ```

use rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName},
};
use rusty_tak::{MAX_EVENT_BYTES, encoding::Reader, listener::crypto_provider, shared_point::zulu};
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
    tak_v1: bool,
    count: Option<usize>,
}

fn usage() -> &'static str {
    "Usage: cot_listener --addr <host:port> --ca <pem> --cert <pem> --key <pem> [options]\n\
     \n\
     Options:\n\
       --addr <host:port>      Rusty TAK mTLS listener address (required)\n\
       --server-name <name>    TLS server name for verification (default: localhost)\n\
       --ca <path>             Server CA certificate PEM (required)\n\
       --cert <path>           Client certificate PEM (required)\n\
       --key <path>            Client private key PEM (required)\n\
       --tak-v1                Negotiate TAK Protocol v1 protobuf before listening\n\
       --count <N>             Exit cleanly after receiving N CoT events\n\
       -h, --help              Show this help message"
}

fn parse_args() -> Result<Args, String> {
    let mut addr = None;
    let mut server_name = "localhost".to_owned();
    let mut ca = None;
    let mut cert = None;
    let mut key = None;
    let mut tak_v1 = false;
    let mut count = None;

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
            "--tak-v1" => tak_v1 = true,
            "--count" => {
                let parsed: usize = next_val("--count")?
                    .parse()
                    .map_err(|e| format!("invalid --count: {e}"))?;
                if parsed == 0 {
                    return Err("--count must be greater than 0".into());
                }
                count = Some(parsed);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    Ok(Args {
        addr: addr.ok_or("missing required --addr")?,
        server_name,
        ca: ca.ok_or("missing required --ca")?,
        cert: cert.ok_or("missing required --cert")?,
        key: key.ok_or("missing required --key")?,
        tak_v1,
        count,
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

fn now_ms() -> io::Result<i64> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    i64::try_from(millis).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn negotiate_tak_v1(reader: &mut Reader<SharedTls>, writer: &mut SharedTls) -> io::Result<()> {
    let started_ms = now_ms()?;
    let now = zulu(started_ms);
    let stale = zulu(started_ms + 60_000);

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

    let request = format!(
        "<event version=\"2.0\" uid=\"rust-example-listener-takp\" type=\"t-x-takp-q\" time=\"{now}\" start=\"{now}\" stale=\"{stale}\" how=\"m-g\">\
         <point lat=\"0\" lon=\"0\" hae=\"0\" ce=\"999999\" le=\"999999\"/>\
         <detail><TakControl><TakRequest version=\"1\"/></TakControl></detail></event>"
    );
    writer.write_all(request.as_bytes())?;
    writer.flush()?;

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

fn summarize(xml: &[u8]) -> io::Result<Option<String>> {
    let text =
        std::str::from_utf8(xml).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let doc = roxmltree::Document::parse(text)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let root = doc.root_element();
    let event_type = root.attribute("type").unwrap_or("-");
    // Skip protocol-negotiation control frames when summarizing CoT events.
    if matches!(event_type, "t-x-takp-v" | "t-x-takp-r") {
        return Ok(None);
    }
    let uid = root.attribute("uid").unwrap_or("-");
    let stale = root.attribute("stale").unwrap_or("-");
    let point = root.children().find(|n| n.has_tag_name("point"));
    let lat = point.and_then(|p| p.attribute("lat")).unwrap_or("-");
    let lon = point.and_then(|p| p.attribute("lon")).unwrap_or("-");
    let callsign = doc
        .descendants()
        .find(|n| n.has_tag_name("contact"))
        .and_then(|c| c.attribute("callsign"))
        .unwrap_or("-");

    Ok(Some(format!(
        "uid={uid} type={event_type} callsign={callsign} lat={lat} lon={lon} stale={stale}"
    )))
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
    while shared.0.borrow().conn.is_handshaking() {
        let mut guard = shared.0.borrow_mut();
        let StreamOwned { conn, sock } = &mut *guard;
        conn.complete_io(sock)?;
    }

    let mut reader = Reader::new(shared.clone(), MAX_EVENT_BYTES);
    let mut writer = shared.clone();

    if args.tak_v1 {
        negotiate_tak_v1(&mut reader, &mut writer)?;
    }

    // Clear the handshake timeout so an idle listener stays connected until
    // events arrive or the peer closes the session.
    shared.0.borrow().sock.set_read_timeout(None)?;
    let mode = if args.tak_v1 { "tak-v1" } else { "xml" };
    eprintln!("listening addr={} encoding={mode}", args.addr);

    let mut received = 0usize;
    let mut stdout = io::stdout().lock();
    while let Some(frame) = reader.next_event()? {
        let Some(summary) = summarize(&frame)? else {
            continue;
        };
        writeln!(stdout, "{summary}")?;
        stdout.flush()?;
        received += 1;
        if args.count.is_some_and(|limit| received >= limit) {
            break;
        }
    }
    Ok(())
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
        eprintln!("cot_listener failed: {err}");
        process::exit(1);
    }
}
