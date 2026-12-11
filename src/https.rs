//! Bounded, one-request HTTPS transport shared by local HTTP workflows.
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::{
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

pub struct Request {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Verified by rustls; never populated from a forwarded HTTP header.
    pub verified_client_leaf: Option<Vec<u8>>,
}
impl Request {
    /// Route-level device policy, separate from enrollment's scoped Basic credentials.
    pub fn authorized_device(&self, store: &crate::device::Store) -> io::Result<String> {
        let leaf = self.verified_client_leaf.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "client certificate required",
            )
        })?;
        let id = crate::device::identity(leaf);
        store.admit(&id)?;
        Ok(id)
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    pub headers: Vec<(&'static str, String)>,
}
impl Response {
    pub fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: "text/plain",
            body: Vec::new(),
            headers: Vec::new(),
        }
    }
}

pub fn bind(
    address: SocketAddr,
    cert: &Path,
    key: &Path,
    client_ca: &Path,
) -> io::Result<(TcpListener, Arc<ServerConfig>)> {
    if !address.ip().is_loopback() {
        return Err(io::Error::other("HTTPS requires a loopback address"));
    }
    bind_network(address, cert, key, client_ca)
}

/// Binds any local address. Use only for listeners whose every route requires
/// an admitted, verified client certificate, such as the browser map.
pub fn bind_network(
    address: SocketAddr,
    cert: &Path,
    key: &Path,
    client_ca: &Path,
) -> io::Result<(TcpListener, Arc<ServerConfig>)> {
    let certs = rustls_pemfile::certs(&mut io::BufReader::new(std::fs::File::open(cert)?))
        .collect::<io::Result<Vec<_>>>()?;
    let key = rustls_pemfile::private_key(&mut io::BufReader::new(std::fs::File::open(key)?))?
        .ok_or_else(|| io::Error::other("missing HTTPS private key"))?;
    let mut roots = rustls::RootCertStore::empty();
    for ca in rustls_pemfile::certs(&mut io::BufReader::new(std::fs::File::open(client_ca)?)) {
        roots.add(ca?).map_err(io::Error::other)?;
    }
    let verifier = rustls::server::WebPkiClientVerifier::builder(Arc::new(roots))
        .allow_unauthenticated()
        .build()
        .map_err(io::Error::other)?;
    let config = ServerConfig::builder()
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs, key)
        .map_err(io::Error::other)?;
    Ok((TcpListener::bind(address)?, Arc::new(config)))
}

fn read_request(input: &mut impl Read) -> io::Result<Request> {
    let invalid = || io::Error::other("invalid HTTP request");
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        if bytes.len() >= 16 * 1024 {
            return Err(invalid());
        }
        let mut byte = [0];
        input.read_exact(&mut byte)?;
        bytes.push(byte[0]);
    }
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut parsed = httparse::Request::new(&mut headers);
    if !parsed.parse(&bytes).map_err(|_| invalid())?.is_complete() {
        return Err(invalid());
    }
    let mut result = Request {
        method: parsed.method.ok_or_else(invalid)?.into(),
        target: parsed.path.ok_or_else(invalid)?.into(),
        headers: Vec::new(),
        body: Vec::new(),
        verified_client_leaf: None,
    };
    for header in parsed.headers {
        // Ambiguous framing and duplicate credentials are never accepted.
        if result.header(header.name).is_some()
            || header.name.eq_ignore_ascii_case("transfer-encoding")
        {
            return Err(invalid());
        }
        result.headers.push((
            header.name.into(),
            std::str::from_utf8(header.value)
                .map_err(|_| invalid())?
                .into(),
        ));
    }
    let size = result
        .header("content-length")
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| invalid())?;
    let package_upload = result.method == "POST"
        && result.target.split('?').next() == Some("/Marti/sync/missionupload");
    let limit = if package_upload {
        crate::package::MAX_REQUEST_BYTES
    } else {
        64 * 1024
    };
    if size > limit {
        if !package_upload {
            return Err(invalid());
        }
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "request body exceeds limit",
        ));
    }
    result.body.resize(size, 0);
    input.read_exact(&mut result.body)?;
    Ok(result)
}

/// At most 16 active requests, each with a ten-second total lifetime including TLS.
/// Never logs request bodies, headers, credentials or underlying parser errors.
pub fn serve(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    handler: impl Fn(Request) -> Response + Send + Sync + 'static,
) -> io::Result<()> {
    let handler = Arc::new(handler);
    let active = Arc::new(AtomicUsize::new(0));
    for socket in listener.incoming() {
        let socket = socket?;
        if active
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < 16).then_some(n + 1)
            })
            .is_err()
        {
            continue;
        }
        let config = config.clone();
        let handler = handler.clone();
        let active = active.clone();
        std::thread::spawn(move || {
            let result = (|| -> io::Result<()> {
                let deadline_socket = socket.try_clone()?;
                let (done, wait) = mpsc::channel::<()>();
                let timer = std::thread::spawn(move || {
                    if matches!(
                        wait.recv_timeout(Duration::from_secs(10)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        let _ = deadline_socket.shutdown(Shutdown::Both);
                    }
                });
                let connection = ServerConnection::new(config).map_err(io::Error::other)?;
                let mut stream = StreamOwned::new(connection, socket);
                let mut head = false;
                let response = match read_request(&mut stream) {
                    Ok(mut request) => {
                        head = request.method == "HEAD";
                        request.verified_client_leaf = stream
                            .conn
                            .peer_certificates()
                            .and_then(|chain| chain.first())
                            .map(|leaf| leaf.to_vec());
                        handler(request)
                    }
                    Err(e) => Response::empty(if e.kind() == io::ErrorKind::FileTooLarge {
                        413
                    } else {
                        400
                    }),
                };
                let reason = match response.status {
                    200 => "OK",
                    206 => "Partial Content",
                    416 => "Range Not Satisfiable",
                    201 => "Created",
                    204 => "No Content",
                    401 => "Unauthorized",
                    403 => "Forbidden",
                    404 => "Not Found",
                    400 => "Bad Request",
                    405 => "Method Not Allowed",
                    409 => "Conflict",
                    413 => "Content Too Large",
                    503 => "Service Unavailable",
                    _ => "Internal Server Error",
                };
                let result = (|| -> io::Result<()> {
                    write!(
                        stream,
                        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n",
                        response.status,
                        reason,
                        response.content_type,
                        response.body.len()
                    )?;
                    for (name, value) in response.headers {
                        if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                            || value.contains(['\r', '\n'])
                            || ["content-length", "transfer-encoding", "connection"]
                                .iter()
                                .any(|reserved| name.eq_ignore_ascii_case(reserved))
                        {
                            return Err(io::Error::other("invalid response header"));
                        }
                        write!(stream, "{name}: {value}\r\n")?;
                    }
                    stream.write_all(b"\r\n")?;
                    if !head {
                        stream.write_all(&response.body)?;
                    }
                    stream.conn.send_close_notify();
                    stream.flush()
                })();
                drop(done);
                let _ = timer.join();
                result
            })();
            if result.is_err() {
                eprintln!("HTTPS connection closed");
            }
            active.fetch_sub(1, Ordering::SeqCst);
        });
    }
    Ok(())
}
