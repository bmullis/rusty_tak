//! Loopback TLS ingress. Only authenticated sessions reach the CoT reader.
use crate::CotReader;
use rustls::{
    RootCertStore, ServerConfig, ServerConnection, StreamOwned, server::WebPkiClientVerifier,
};
use std::{
    fs::File,
    io::{self, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

/// Shared TLS crypto provider backed by `ring`, matching the crate's `ring` feature.
#[allow(deprecated)] // rustls 0.23.48+ deprecated ring::default_provider for lacking PQ support; this crate intentionally uses ring.
pub fn crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub(crate) fn certificates(
    path: &Path,
) -> io::Result<Vec<rustls::pki_types::CertificateDer<'static>>> {
    let file = File::open(path)
        .map_err(|e| invalid(format!("read certificate file {}: {e}", path.display())))?;
    let certs = rustls_pemfile::certs(&mut BufReader::new(file))
        .collect::<io::Result<Vec<_>>>()
        .map_err(|e| invalid(format!("parse certificate file {}: {e}", path.display())))?;
    if certs.is_empty() {
        return Err(invalid(format!(
            "certificate file {} contains no PEM certificates",
            path.display()
        )));
    }
    Ok(certs)
}

/// Validates all TLS files before binding on an explicit loopback address.
/// The trust bundle contains client CA certificates.
pub fn bind(
    address: SocketAddr,
    certificate: &Path,
    private_key: &Path,
    client_ca: &Path,
) -> io::Result<(TcpListener, Arc<ServerConfig>)> {
    if !address.ip().is_loopback() {
        return Err(invalid(
            "--bind must be an explicit loopback IP address and port (pass --allow-non-loopback-bind to bind a network interface)",
        ));
    }
    bind_network(address, certificate, private_key, client_ca)
}

/// Validates all TLS files before binding on any local interface.
/// Only invoke when the operator explicitly opts into non-loopback mTLS CoT ingress
/// (for example, inside a container publishing a loopback-bound host port).
pub fn bind_network(
    address: SocketAddr,
    certificate: &Path,
    private_key: &Path,
    client_ca: &Path,
) -> io::Result<(TcpListener, Arc<ServerConfig>)> {
    let chain = certificates(certificate)?;
    let file = File::open(private_key)
        .map_err(|e| invalid(format!("read private key {}: {e}", private_key.display())))?;
    let key = rustls_pemfile::private_key(&mut BufReader::new(file))
        .map_err(|e| invalid(format!("parse private key {}: {e}", private_key.display())))?
        .ok_or_else(|| {
            invalid(format!(
                "private key {} contains no supported PEM key",
                private_key.display()
            ))
        })?;
    let mut roots = RootCertStore::empty();
    for cert in certificates(client_ca)? {
        roots.add(cert).map_err(|e| {
            invalid(format!(
                "invalid client CA certificate in {}: {e}",
                client_ca.display()
            ))
        })?;
    }
    let provider = crypto_provider();
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
            .build()
            .map_err(|e| invalid(format!("invalid client trust bundle: {e}")))?;
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| invalid(format!("invalid TLS protocol versions: {e}")))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(chain, key)
        .map_err(|e| invalid(format!("invalid server certificate/private key: {e}")))?;
    let listener =
        TcpListener::bind(address).map_err(|e| invalid(format!("bind {address}: {e}")))?;
    Ok((listener, Arc::new(config)))
}

/// Authenticates before invoking the handler. Identity is the verified leaf
/// certificate DER, never a sender-controlled CoT UID. Errors close this session.
pub fn receive(
    socket: TcpStream,
    config: Arc<ServerConfig>,
    mut on_event: impl FnMut(&[u8], Vec<u8>),
) -> io::Result<()> {
    let (stream, identity) = authenticate(socket, config)?;
    for event in CotReader::new(stream) {
        on_event(&identity, event?);
    }
    Ok(())
}

pub(crate) fn authenticate(
    socket: TcpStream,
    config: Arc<ServerConfig>,
) -> io::Result<(StreamOwned<ServerConnection, TcpStream>, Vec<u8>)> {
    authenticate_with_timeout(socket, config, Duration::from_secs(10))
}

pub(crate) fn authenticate_with_timeout(
    socket: TcpStream,
    config: Arc<ServerConfig>,
    timeout: Duration,
) -> io::Result<(StreamOwned<ServerConnection, TcpStream>, Vec<u8>)> {
    let deadline = Instant::now() + timeout;
    let connection = ServerConnection::new(config).map_err(|e| invalid(e.to_string()))?;
    let mut stream = StreamOwned::new(connection, socket);
    while stream.conn.is_handshaking() {
        stream.conn.complete_io(&mut HandshakeIo {
            socket: &mut stream.sock,
            deadline,
        })?;
    }
    let identity = stream
        .conn
        .peer_certificates()
        .and_then(|chain| chain.first())
        .ok_or_else(|| invalid("TLS session has no authenticated client certificate"))?
        .to_vec();
    stream
        .sock
        .set_read_timeout(Some(Duration::from_secs(10)))?;
    stream
        .sock
        .set_write_timeout(Some(Duration::from_secs(10)))?;
    Ok((stream, identity))
}

// complete_io can perform multiple reads; each one gets only the time remaining.
pub(crate) struct HandshakeIo<'a> {
    pub socket: &'a mut TcpStream,
    pub deadline: Instant,
}
impl HandshakeIo<'_> {
    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "TLS handshake deadline"))
    }
}
impl Read for HandshakeIo<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.socket.set_read_timeout(Some(self.remaining()?))?;
        self.socket.read(bytes)
    }
}
impl Write for HandshakeIo<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.socket.set_write_timeout(Some(self.remaining()?))?;
        self.socket.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}
