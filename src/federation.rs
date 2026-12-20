//! Pinned one-hop federation credentials: Rust XML or opt-in outgoing official v2.
use crate::{device, listener, server::Limits};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
};
use std::{
    fs::File,
    io::{self, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};

pub(crate) enum Stream {
    Server(StreamOwned<ServerConnection, TcpStream>),
    Client(StreamOwned<ClientConnection, TcpStream>),
    Official(crate::federation_v2::Stream),
}
impl Stream {
    pub fn socket(&self) -> &TcpStream {
        match self {
            Self::Server(s) => &s.sock,
            Self::Client(s) => &s.sock,
            Self::Official(s) => &s.socket,
        }
    }
}
impl Read for Stream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Server(s) => s.read(bytes),
            Self::Client(s) => s.read(bytes),
            Self::Official(s) => s.read(bytes),
        }
    }
}
impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Server(s) => s.write(bytes),
            Self::Client(s) => s.write(bytes),
            Self::Official(s) => s.write(bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Server(s) => s.flush(),
            Self::Client(s) => s.flush(),
            Self::Official(s) => s.flush(),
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

/// Snapshot of pinned federation configuration and live peer link state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TelemetrySnapshot {
    pub configured: bool,
    pub transport: Option<&'static str>,
    pub bind_addr: Option<String>,
    pub connect_addr: Option<String>,
    pub peer_identity: Option<String>,
    pub channel: Option<String>,
    pub hostname: Option<String>,
    pub connected: bool,
    pub last_activity_at_ms: Option<i64>,
}

#[derive(Default)]
struct TelemetryInner {
    active_links: usize,
    snapshot: TelemetrySnapshot,
}

/// Thread-safe handle to federation configuration and live peer link state.
#[derive(Clone, Default)]
pub struct Telemetry(Arc<Mutex<TelemetryInner>>);

pub(crate) struct LinkGuard(Telemetry);

impl Drop for LinkGuard {
    fn drop(&mut self) {
        let mut guard = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.active_links = guard.active_links.saturating_sub(1);
        guard.snapshot.connected = guard.active_links > 0;
    }
}

impl Telemetry {
    fn configured(
        bind_addr: SocketAddr,
        connect: Option<SocketAddr>,
        peer: &Peer,
        hostname: String,
    ) -> Self {
        Self(Arc::new(Mutex::new(TelemetryInner {
            active_links: 0,
            snapshot: TelemetrySnapshot {
                configured: true,
                transport: Some("xml"),
                bind_addr: Some(bind_addr.to_string()),
                connect_addr: connect.map(|a| a.to_string()),
                peer_identity: Some(peer.identity.clone()),
                channel: Some(peer.channel.clone()),
                hostname: Some(hostname),
                connected: false,
                last_activity_at_ms: None,
            },
        })))
    }

    fn set_transport(&self, transport: &'static str) {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.snapshot.transport = Some(transport);
    }

    pub(crate) fn connect(&self) -> LinkGuard {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.active_links = guard.active_links.saturating_add(1);
        guard.snapshot.connected = guard.active_links > 0;
        guard.snapshot.last_activity_at_ms = Some(crate::shared_point::now_ms());
        LinkGuard(self.clone())
    }

    pub(crate) fn record_activity(&self) {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.snapshot.last_activity_at_ms = Some(crate::shared_point::now_ms());
    }

    pub fn snapshot(&self) -> TelemetrySnapshot {
        let guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut snap = guard.snapshot.clone();
        snap.connected = guard.active_links > 0;
        snap
    }
}

pub struct Federation {
    pub(crate) official_v2: bool,
    pub(crate) listener: TcpListener,
    pub(crate) server: Arc<ServerConfig>,
    pub(crate) client: Arc<ClientConfig>,
    pub(crate) peer: Peer,
    pub(crate) connect: Option<SocketAddr>,
    pub(crate) hostname: rustls::pki_types::ServerName<'static>,
    pub(crate) telemetry: Telemetry,
}
impl Federation {
    /// Opt into the narrow outgoing official v2 transport; incoming XML remains disabled.
    pub fn use_official_v2(mut self) -> io::Result<Self> {
        if self.connect.is_none() {
            return Err(io::Error::other("official v2 requires outgoing target"));
        }
        self.official_v2 = true;
        Arc::make_mut(&mut self.client).alpn_protocols = vec![b"h2".to_vec()];
        self.telemetry.set_transport("official-v2");
        Ok(self)
    }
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
        let hostname_text = hostname.clone();
        let hostname =
            rustls::pki_types::ServerName::try_from(hostname).map_err(io::Error::other)?;
        let mut roots = RootCertStore::empty();
        for cert in listener::certificates(ca)? {
            roots.add(cert).map_err(io::Error::other)?;
        }
        let client = ClientConfig::builder_with_provider(listener::crypto_provider())
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_root_certificates(roots)
            .with_client_auth_cert(
                listener::certificates(cert)?,
                rustls_pemfile::private_key(&mut BufReader::new(File::open(key)?))?
                    .ok_or_else(|| io::Error::other("missing federation private key"))?,
            )
            .map_err(io::Error::other)?;
        let (listener, server) = listener::bind(address, cert, key, ca)?;
        let local_addr = listener.local_addr()?;
        let telemetry = Telemetry::configured(local_addr, connect, &peer, hostname_text);
        Ok(Self {
            official_v2: false,
            listener,
            server,
            client: Arc::new(client),
            peer,
            connect,
            hostname,
            telemetry,
        })
    }
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
    /// Shareable handle to federation configuration and live peer link telemetry.
    pub fn telemetry(&self) -> Telemetry {
        self.telemetry.clone()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_link_guards_keep_connected_until_last_drops() {
        let peer = Peer::new(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
            "ops".into(),
        )
        .unwrap();
        let telemetry = Telemetry::configured(
            "127.0.0.1:9000".parse().unwrap(),
            None,
            &peer,
            "localhost".into(),
        );
        assert!(!telemetry.snapshot().connected);

        let first = telemetry.connect();
        assert!(telemetry.snapshot().connected);
        assert!(telemetry.snapshot().last_activity_at_ms.is_some());

        // Simulate a fast peer reconnect acquiring a new LinkGuard before the
        // exiting session drops its old LinkGuard.
        let second = telemetry.connect();
        assert!(telemetry.snapshot().connected);

        drop(first);
        assert!(
            telemetry.snapshot().connected,
            "dropping the exiting session guard must not clear connected while the new link is active"
        );

        drop(second);
        assert!(
            !telemetry.snapshot().connected,
            "connected must return to false once the last active link guard drops"
        );
    }
}
