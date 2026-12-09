//! Experimental one-hop XML peer transport, not official TAK federation v2.
use crate::{device, listener, server::Limits};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
};
use std::{
    fs::File,
    io::{self, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::Arc,
    time::Instant,
};

pub(crate) enum Stream {
    Server(StreamOwned<ServerConnection, TcpStream>),
    Client(StreamOwned<ClientConnection, TcpStream>),
}
impl Stream {
    pub fn socket(&self) -> &TcpStream {
        match self {
            Self::Server(s) => &s.sock,
            Self::Client(s) => &s.sock,
        }
    }
}
impl Read for Stream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Server(s) => s.read(bytes),
            Self::Client(s) => s.read(bytes),
        }
    }
}
impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Server(s) => s.write(bytes),
            Self::Client(s) => s.write(bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Server(s) => s.flush(),
            Self::Client(s) => s.flush(),
        }
    }
}

#[derive(Clone)]
pub struct Peer {
    pub(crate) identity: String,
    pub(crate) channel: String,
}
impl Peer {
    pub fn new(identity: String, channel: String) -> io::Result<Self> {
        if identity.len() != 64
            || !identity
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || channel.is_empty()
            || channel.len() > 64
            || !channel
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid federation peer fingerprint or channel",
            ));
        }
        Ok(Self { identity, channel })
    }
    pub(crate) fn verify(&self, leaf: &[u8]) -> io::Result<()> {
        if device::identity(leaf) != self.identity {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unconfigured federation peer",
            ));
        }
        Ok(())
    }
}

pub struct Federation {
    pub(crate) listener: TcpListener,
    pub(crate) server: Arc<ServerConfig>,
    pub(crate) client: Arc<ClientConfig>,
    pub(crate) peer: Peer,
    pub(crate) connect: Option<SocketAddr>,
    pub(crate) hostname: rustls::pki_types::ServerName<'static>,
}
impl Federation {
    /// Credentials are dedicated to federation; the peer CA is independent of client ingress.
    #[allow(clippy::too_many_arguments)]
    pub fn bind(
        address: SocketAddr,
        cert: &Path,
        key: &Path,
        ca: &Path,
        peer: Peer,
        connect: Option<SocketAddr>,
        hostname: String,
    ) -> io::Result<Self> {
        if connect.is_some_and(|a| !a.ip().is_loopback()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "federation target must be loopback",
            ));
        }
        let hostname =
            rustls::pki_types::ServerName::try_from(hostname).map_err(io::Error::other)?;
        let mut roots = RootCertStore::empty();
        for cert in listener::certificates(ca)? {
            roots.add(cert).map_err(io::Error::other)?;
        }
        let client = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_client_auth_cert(
                listener::certificates(cert)?,
                rustls_pemfile::private_key(&mut BufReader::new(File::open(key)?))?
                    .ok_or_else(|| io::Error::other("missing federation private key"))?,
            )
            .map_err(io::Error::other)?;
        let (listener, server) = listener::bind(address, cert, key, ca)?;
        Ok(Self {
            listener,
            server,
            client: Arc::new(client),
            peer,
            connect,
            hostname,
        })
    }
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
}

pub(crate) fn connect(
    socket: TcpStream,
    config: Arc<ClientConfig>,
    hostname: rustls::pki_types::ServerName<'static>,
    limits: &Limits,
) -> io::Result<(Stream, Vec<u8>)> {
    let mut stream = StreamOwned::new(
        ClientConnection::new(config, hostname).map_err(io::Error::other)?,
        socket,
    );
    let deadline = Instant::now() + limits.handshake_timeout;
    while stream.conn.is_handshaking() {
        stream.conn.complete_io(&mut listener::HandshakeIo {
            socket: &mut stream.sock,
            deadline,
        })?;
    }
    let identity = stream
        .conn
        .peer_certificates()
        .and_then(|c| c.first())
        .ok_or_else(|| io::Error::other("missing federation server certificate"))?
        .to_vec();
    Ok((Stream::Client(stream), identity))
}
