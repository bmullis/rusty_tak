//! Bounded HTTPS transport shared by local HTTP workflows.
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::{
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_DEFAULT_BODY_BYTES: usize = 64 * 1024;
const WRITE_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub max_connections: usize,
    pub keep_alive: bool,
    pub request_timeout: Duration,
    pub idle_timeout: Duration,
    pub max_requests_per_connection: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_connections: 16,
            keep_alive: false,
            request_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(15),
            max_requests_per_connection: 1,
        }
    }
}

impl Options {
    /// Bounded HTTP/1.1 keep-alive settings for interactive browser map clients.
    pub fn browser_map() -> Self {
        Self {
            max_connections: 64,
            keep_alive: true,
            request_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(15),
            max_requests_per_connection: 512,
        }
    }
}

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

/// Incrementally writes chunks to an open TLS HTTP/1.1 streaming response (such as SSE).
pub struct StreamWriter<'a> {
    stream: &'a mut StreamOwned<ServerConnection, TcpStream>,
}

impl StreamWriter<'_> {
    /// Write a single frame or comment chunk and flush it immediately over TLS.
    pub fn write_chunk(&mut self, bytes: &[u8], timeout: Duration) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let deadline = Instant::now() + timeout;
        for chunk in bytes.chunks(WRITE_CHUNK_BYTES) {
            self.stream
                .sock
                .set_write_timeout(Some(remaining(deadline)?))?;
            self.stream.write_all(chunk)?;
        }
        self.stream
            .sock
            .set_write_timeout(Some(remaining(deadline)?))?;
        self.stream.flush()
    }

    /// Non-blocking probe to detect if the peer closed the TLS/TCP stream while idle.
    pub fn is_peer_closed(&mut self) -> bool {
        if self.stream.sock.set_nonblocking(true).is_err() {
            return true;
        }
        let mut probe = [0u8; 64];
        let closed = match self.stream.read(&mut probe) {
            Ok(0) => true,
            Ok(_) => false,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                false
            }
            Err(_) => true,
        };
        let _ = self.stream.sock.set_nonblocking(false);
        closed
    }
}

/// Long-lived HTTP/1.1 streaming response (always closes the connection when done).
pub struct StreamResponse {
    pub status: u16,
    pub content_type: &'static str,
    pub headers: Vec<(&'static str, String)>,
    pub run: Box<dyn FnOnce(&mut StreamWriter<'_>) + Send>,
}

/// Output of a streaming-capable HTTPS handler.
pub enum HandlerOutput {
    Buffered(Response),
    Stream(StreamResponse),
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
    let provider = crate::listener::crypto_provider();
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots),
        Arc::clone(&provider),
    )
    .allow_unauthenticated()
    .build()
    .map_err(io::Error::other)?;
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs, key)
        .map_err(io::Error::other)?;
    Ok((TcpListener::bind(address)?, Arc::new(config)))
}

struct ActiveSlot(Arc<AtomicUsize>);
impl Drop for ActiveSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct BufferedTls {
    stream: StreamOwned<ServerConnection, TcpStream>,
    buf: Vec<u8>,
    pos: usize,
}

impl BufferedTls {
    fn new(stream: StreamOwned<ServerConnection, TcpStream>) -> Self {
        Self {
            stream,
            buf: Vec::new(),
            pos: 0,
        }
    }

    fn buffered(&self) -> &[u8] {
        &self.buf[self.pos..]
    }

    fn consume(&mut self, n: usize) {
        self.pos += n;
        if self.pos >= self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        }
    }

    fn fill(&mut self, timeout: Duration) -> io::Result<usize> {
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        self.stream.sock.set_read_timeout(Some(timeout))?;
        let mut chunk = [0u8; 8192];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(n) => {
                    self.buf.extend_from_slice(&chunk[..n]);
                    return Ok(n);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "HTTPS deadline exceeded"))
}

fn complete_handshake(
    stream: &mut StreamOwned<ServerConnection, TcpStream>,
    deadline: Instant,
) -> io::Result<()> {
    while stream.conn.is_handshaking() {
        let left = remaining(deadline)?;
        stream.sock.set_read_timeout(Some(left))?;
        stream.sock.set_write_timeout(Some(left))?;
        match stream.conn.complete_io(&mut stream.sock) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn read_request(
    conn: &mut BufferedTls,
    first_timeout: Duration,
    request_timeout: Duration,
) -> io::Result<Option<(Request, bool, Instant)>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP request");
    if conn.buffered().is_empty() {
        match conn.fill(first_timeout) {
            Ok(0) => return Ok(None),
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::BrokenPipe
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        }
    }
    let deadline = Instant::now() + request_timeout;
    let end = loop {
        if let Some(pos) = conn.buffered().windows(4).position(|w| w == b"\r\n\r\n") {
            let end = pos + 4;
            if end > MAX_HEADER_BYTES {
                return Err(invalid());
            }
            break end;
        }
        if conn.buffered().len() >= MAX_HEADER_BYTES {
            return Err(invalid());
        }
        let n = conn.fill(remaining(deadline)?)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete HTTP request",
            ));
        }
    };
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Request::new(&mut headers);
    if !matches!(
        parsed
            .parse(&conn.buffered()[..end])
            .map_err(|_| invalid())?,
        httparse::Status::Complete(consumed) if consumed == end
    ) {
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
    let client_keep_alive = parsed.version == Some(1)
        && !result.header("connection").is_some_and(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("close"))
        });
    let size = match result.header("content-length") {
        None => 0,
        Some(raw) if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) => {
            raw.parse::<usize>().map_err(|_| invalid())?
        }
        Some(_) => return Err(invalid()),
    };
    let package_upload = result.method == "POST"
        && result.target.split('?').next() == Some("/Marti/sync/missionupload");
    let limit = if package_upload {
        crate::package::MAX_REQUEST_BYTES
    } else {
        MAX_DEFAULT_BODY_BYTES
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
    conn.consume(end);
    let mut body = Vec::with_capacity(size);
    while body.len() < size {
        if !conn.buffered().is_empty() {
            let take = (size - body.len()).min(conn.buffered().len());
            body.extend_from_slice(&conn.buffered()[..take]);
            conn.consume(take);
        } else {
            let n = conn.fill(remaining(deadline)?)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete HTTP body",
                ));
            }
        }
    }
    result.body = body;
    Ok(Some((result, client_keep_alive, deadline)))
}

fn status_reason(status: u16) -> &'static str {
    match status {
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
    }
}

fn write_stream_headers(
    stream: &mut StreamOwned<ServerConnection, TcpStream>,
    status: u16,
    content_type: &'static str,
    headers: Vec<(&'static str, String)>,
    deadline: Instant,
) -> io::Result<()> {
    let reason = status_reason(status);
    let has_cache_control = headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("cache-control"));
    let mut wire = Vec::with_capacity(256);
    write!(
        wire,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nConnection: close\r\n",
    )?;
    if !has_cache_control {
        wire.extend_from_slice(b"Cache-Control: no-store\r\n");
    }
    for (name, value) in headers {
        if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || value.contains(['\r', '\n'])
            || ["content-length", "transfer-encoding", "connection"]
                .iter()
                .any(|reserved| name.eq_ignore_ascii_case(reserved))
        {
            return Err(io::Error::other("invalid response header"));
        }
        write!(wire, "{name}: {value}\r\n")?;
    }
    wire.extend_from_slice(b"\r\n");
    stream.sock.set_write_timeout(Some(remaining(deadline)?))?;
    stream.write_all(&wire)?;
    stream.sock.set_write_timeout(Some(remaining(deadline)?))?;
    stream.flush()
}

fn write_response(
    stream: &mut StreamOwned<ServerConnection, TcpStream>,
    response: Response,
    head: bool,
    keep_alive: bool,
    deadline: Instant,
) -> io::Result<()> {
    let reason = status_reason(response.status);
    let connection = if keep_alive { "keep-alive" } else { "close" };
    let has_cache_control = response
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("cache-control"));
    let mut wire = Vec::with_capacity(256 + if head { 0 } else { response.body.len() });
    write!(
        wire,
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: {}\r\n",
        response.status,
        reason,
        response.content_type,
        response.body.len(),
        connection,
    )?;
    if !has_cache_control {
        wire.extend_from_slice(b"Cache-Control: no-store\r\n");
    }
    for (name, value) in response.headers {
        if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || value.contains(['\r', '\n'])
            || ["content-length", "transfer-encoding", "connection"]
                .iter()
                .any(|reserved| name.eq_ignore_ascii_case(reserved))
        {
            return Err(io::Error::other("invalid response header"));
        }
        write!(wire, "{name}: {value}\r\n")?;
    }
    wire.extend_from_slice(b"\r\n");
    if !head {
        wire.extend_from_slice(&response.body);
    }
    for chunk in wire.chunks(WRITE_CHUNK_BYTES) {
        stream.sock.set_write_timeout(Some(remaining(deadline)?))?;
        stream.write_all(chunk)?;
    }
    if !keep_alive {
        stream.conn.send_close_notify();
    }
    stream.sock.set_write_timeout(Some(remaining(deadline)?))?;
    stream.flush()
}

/// At most 16 active one-request connections, with a ten-second TLS handshake
/// budget, a ten-second wait for the request to begin, and a ten-second
/// request/response deadline.
/// Never logs request bodies, headers, credentials or underlying parser errors.
pub fn serve(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    handler: impl Fn(Request) -> Response + Send + Sync + 'static,
) -> io::Result<()> {
    serve_with_options(listener, config, Options::default(), handler)
}

/// Serve HTTPS with explicit connection concurrency and keep-alive bounds.
/// Never logs request bodies, headers, credentials or underlying parser errors.
pub fn serve_with_options(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    options: Options,
    handler: impl Fn(Request) -> Response + Send + Sync + 'static,
) -> io::Result<()> {
    serve_with_stream_options(listener, config, options, move |request| {
        HandlerOutput::Buffered(handler(request))
    })
}

/// Serve HTTPS with explicit connection concurrency, keep-alive bounds, and
/// streaming responses (such as Server-Sent Events).
///
/// When a handler returns [`HandlerOutput::Stream`], the general HTTP connection
/// slot is released immediately after response headers are written so long-lived
/// streams governed by their own concurrency cap cannot starve normal API or
/// tile requests.
/// Never logs request bodies, headers, credentials or underlying parser errors.
pub fn serve_with_stream_options(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    options: Options,
    handler: impl Fn(Request) -> HandlerOutput + Send + Sync + 'static,
) -> io::Result<()> {
    if options.max_connections == 0
        || options.request_timeout.is_zero()
        || (options.keep_alive && options.idle_timeout.is_zero())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "HTTPS limits must be nonzero",
        ));
    }
    let max_requests = if options.keep_alive {
        options.max_requests_per_connection.max(1)
    } else {
        1
    };
    let handler = Arc::new(handler);
    let active = Arc::new(AtomicUsize::new(0));
    for socket in listener.incoming() {
        let socket = socket?;
        if active
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < options.max_connections).then_some(n + 1)
            })
            .is_err()
        {
            let _ = socket.shutdown(Shutdown::Both);
            continue;
        }
        let mut slot = Some(ActiveSlot(active.clone()));
        let config = config.clone();
        let handler = handler.clone();
        std::thread::spawn(move || {
            let result = (|| -> io::Result<()> {
                let _ = socket.set_nodelay(true);
                let connection = ServerConnection::new(config).map_err(io::Error::other)?;
                let mut stream = StreamOwned::new(connection, socket);
                complete_handshake(&mut stream, Instant::now() + options.request_timeout)?;
                let peer_leaf = stream
                    .conn
                    .peer_certificates()
                    .and_then(|chain| chain.first())
                    .map(|leaf| leaf.to_vec());
                let mut conn = BufferedTls::new(stream);
                let mut served = 0usize;
                loop {
                    let first_timeout = if served == 0 {
                        options.request_timeout
                    } else {
                        options.idle_timeout
                    };
                    match read_request(&mut conn, first_timeout, options.request_timeout) {
                        Ok(Some((mut request, client_keep_alive, deadline))) => {
                            served += 1;
                            let head = request.method == "HEAD";
                            request.verified_client_leaf = peer_leaf.clone();
                            match handler(request) {
                                HandlerOutput::Buffered(response) => {
                                    let keep_alive = options.keep_alive
                                        && client_keep_alive
                                        && served < max_requests
                                        && !matches!(
                                            response.status,
                                            400 | 401 | 403 | 413 | 500..=599
                                        );
                                    write_response(
                                        &mut conn.stream,
                                        response,
                                        head,
                                        keep_alive,
                                        deadline,
                                    )?;
                                    if !keep_alive {
                                        return Ok(());
                                    }
                                }
                                HandlerOutput::Stream(stream_response) => {
                                    write_stream_headers(
                                        &mut conn.stream,
                                        stream_response.status,
                                        stream_response.content_type,
                                        stream_response.headers,
                                        deadline,
                                    )?;
                                    // Release the bounded HTTP request slot before entering the
                                    // long-lived stream loop (governed by its own SSE guard).
                                    drop(slot.take());
                                    let mut writer = StreamWriter {
                                        stream: &mut conn.stream,
                                    };
                                    (stream_response.run)(&mut writer);
                                    let _ = conn
                                        .stream
                                        .sock
                                        .set_write_timeout(Some(Duration::from_secs(1)));
                                    conn.stream.conn.send_close_notify();
                                    let _ = conn.stream.flush();
                                    return Ok(());
                                }
                            }
                        }
                        Ok(None) => {
                            let _ = conn
                                .stream
                                .sock
                                .set_write_timeout(Some(Duration::from_secs(1)));
                            conn.stream.conn.send_close_notify();
                            let _ = conn.stream.flush();
                            return Ok(());
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::FileTooLarge | io::ErrorKind::InvalidData
                            ) =>
                        {
                            let status = if e.kind() == io::ErrorKind::FileTooLarge {
                                413
                            } else {
                                400
                            };
                            let deadline = Instant::now() + options.request_timeout;
                            return write_response(
                                &mut conn.stream,
                                Response::empty(status),
                                false,
                                false,
                                deadline,
                            );
                        }
                        Err(e) => return Err(e),
                    }
                }
            })();
            drop(slot);
            if result.is_err() {
                eprintln!("HTTPS connection closed");
            }
        });
    }
    Ok(())
}
