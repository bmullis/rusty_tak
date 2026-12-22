//! Bounded listener lifecycle, independent of credential loading.
use crate::{
    event_sink::{EventSink, EventSource},
    relay::Channel,
    store_registry::StoreRegistry,
};
use rustls::ServerConfig;
use std::{
    io,
    net::{Shutdown, TcpListener},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

type LeafEventCallback = Arc<dyn Fn(&[u8], &[u8]) + Send + Sync>;
type IdentityEventCallback = Arc<dyn Fn(&str, &[u8]) + Send + Sync>;

#[derive(Clone, Debug)]
pub struct Limits {
    /// Advertise and negotiate TAK version 1; false preserves legacy XML streams.
    pub tak_v1: bool,
    pub connections: usize,
    pub handshake_timeout: Duration,
    /// Absolute budget from XML markup or protobuf magic; excludes idle time.
    pub frame_timeout: Duration,
    pub frame_bytes: usize,
    pub recipient_queue: usize,
    pub write_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            tak_v1: false,
            connections: 64,
            handshake_timeout: Duration::from_secs(10),
            frame_timeout: Duration::from_secs(10),
            frame_bytes: crate::MAX_EVENT_BYTES,
            recipient_queue: 16,
            write_timeout: Duration::from_secs(10),
        }
    }
}

impl Limits {
    pub fn validate(&self) -> io::Result<()> {
        if self.connections == 0
            || self.frame_bytes == 0
            || self.recipient_queue == 0
            || self.handshake_timeout.is_zero()
            || self.frame_timeout.is_zero()
            || self.write_timeout.is_zero()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "session limits must be nonzero",
            ));
        }
        Ok(())
    }
}

/// Configuration for [`serve`], replacing the telescoping `serve_with_*` entrypoints.
///
/// Only `listener`, `tls_config`, and `stop` are required; every optional
/// collaborator defaults to disabled or its `Default` handle.
pub struct ServeConfig {
    pub listener: TcpListener,
    pub tls_config: Arc<ServerConfig>,
    pub stop: Arc<AtomicBool>,
    pub policy: Option<crate::device::Store>,
    pub limits: Limits,
    pub monitor: crate::monitor::Monitor,
    pub federation: Option<crate::federation::Federation>,
    pub points: Option<Arc<crate::shared_point::Points>>,
    pub udp_ingest: Option<crate::udp_ingest::UdpIngest>,
    pub emergencies: Option<Arc<crate::emergency::Store>>,
    pub session_registry: Option<crate::relay::SessionRegistry>,
    pub broadcaster: Option<crate::relay::Broadcaster>,
    on_event: Option<LeafEventCallback>,
    on_udp_event: Option<IdentityEventCallback>,
    on_peer_event: Option<LeafEventCallback>,
}

impl ServeConfig {
    /// Create a minimal server configuration with default limits, a fresh
    /// monitor, no optional stores or transports, and no-op event callbacks.
    pub fn new(
        listener: TcpListener,
        tls_config: Arc<ServerConfig>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            listener,
            tls_config,
            stop,
            policy: None,
            limits: Limits::default(),
            monitor: crate::monitor::Monitor::default(),
            federation: None,
            points: None,
            udp_ingest: None,
            emergencies: None,
            session_registry: None,
            broadcaster: None,
            on_event: None,
            on_udp_event: None,
            on_peer_event: None,
        }
    }

    /// Populate relay-relevant stores (`devices`, `points`, `emergencies`) from a
    /// [`StoreRegistry`].
    pub fn with_stores(mut self, stores: &StoreRegistry) -> Self {
        self.policy = stores.devices().cloned();
        self.points = stores.points().cloned();
        self.emergencies = stores.emergencies().cloned();
        self
    }

    pub fn with_policy(mut self, policy: Option<crate::device::Store>) -> Self {
        self.policy = policy;
        self
    }

    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    pub fn with_monitor(mut self, monitor: crate::monitor::Monitor) -> Self {
        self.monitor = monitor;
        self
    }

    pub fn with_federation(mut self, federation: Option<crate::federation::Federation>) -> Self {
        self.federation = federation;
        self
    }

    pub fn with_points(mut self, points: Option<Arc<crate::shared_point::Points>>) -> Self {
        self.points = points;
        self
    }

    pub fn with_udp_ingest(mut self, udp_ingest: Option<crate::udp_ingest::UdpIngest>) -> Self {
        self.udp_ingest = udp_ingest;
        self
    }

    pub fn with_emergencies(mut self, emergencies: Option<Arc<crate::emergency::Store>>) -> Self {
        self.emergencies = emergencies;
        self
    }

    pub fn with_sessions(
        mut self,
        session_registry: Option<crate::relay::SessionRegistry>,
    ) -> Self {
        self.session_registry = session_registry;
        self
    }

    pub fn with_broadcaster(mut self, broadcaster: Option<crate::relay::Broadcaster>) -> Self {
        self.broadcaster = broadcaster;
        self
    }

    /// Wire a unified [`EventSink`] across mTLS client, loopback UDP ingest, and
    /// pinned federation peer ingress.
    pub fn with_event_sink(self, sink: EventSink) -> Self {
        let sink = Arc::new(sink);
        let mtls = Arc::clone(&sink);
        let udp = Arc::clone(&sink);
        let peer = sink;
        self.with_on_event(move |leaf, event| {
            mtls.observe_leaf(EventSource::MtlsClient, leaf, event);
        })
        .with_on_udp_event(move |identity, event| {
            udp.observe_identity(EventSource::UdpIngest, identity, event);
        })
        .with_on_peer_event(move |leaf, event| {
            peer.observe_leaf(EventSource::FederationPeer, leaf, event);
        })
    }

    /// Register a callback for accepted local mTLS client CoT events.
    pub fn with_on_event(
        mut self,
        callback: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
    ) -> Self {
        self.on_event = Some(Arc::new(callback));
        self
    }

    /// Register a callback for accepted loopback UDP ingest CoT events.
    pub fn with_on_udp_event(
        mut self,
        callback: impl Fn(&str, &[u8]) + Send + Sync + 'static,
    ) -> Self {
        self.on_udp_event = Some(Arc::new(callback));
        self
    }

    /// Register a callback for verified pinned federation peer CoT events.
    pub fn with_on_peer_event(
        mut self,
        callback: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
    ) -> Self {
        self.on_peer_event = Some(Arc::new(callback));
        self
    }
}

/// Serve the bounded local CoT relay according to `config`.
///
/// Stops accepting when `config.stop` is set, closes every socket (including
/// in-flight handshakes), and joins all session, UDP, and federation workers
/// before returning. Excess connections are closed before spawn.
pub fn serve(config: ServeConfig) -> io::Result<()> {
    let ServeConfig {
        listener,
        tls_config,
        stop,
        policy,
        limits,
        monitor,
        federation,
        points,
        udp_ingest,
        emergencies,
        session_registry,
        broadcaster,
        on_event,
        on_udp_event,
        on_peer_event,
    } = config;

    limits.validate()?;
    if points.is_some() && policy.is_none() {
        return Err(io::Error::other("shared points require device policy"));
    }
    if udp_ingest.is_some() && policy.is_none() {
        return Err(io::Error::other("UDP ingest requires device policy"));
    }
    if emergencies.is_some() && policy.is_none() {
        return Err(io::Error::other("emergencies require device policy"));
    }
    if let (Some(ingest), Some(fed)) = (&udp_ingest, &federation)
        && ingest.identity() == fed.peer.identity
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "UDP ingest identity cannot match reserved federation peer",
        ));
    }
    listener.set_nonblocking(true)?;
    if federation.is_some() && policy.is_none() {
        return Err(io::Error::other("federation requires device policy"));
    }
    if let Some(f) = &federation {
        f.listener.set_nonblocking(true)?;
    }
    let channel = match &federation {
        Some(f) => Channel::federated(monitor.clone(), f.peer.clone(), f.telemetry.clone()),
        None => Channel::monitored(monitor.clone()),
    };
    let channel = match points {
        Some(points) => channel.with_points(points),
        None => channel,
    };
    let channel = match emergencies {
        Some(emergencies) => channel.with_emergencies(emergencies),
        None => channel,
    };
    let channel = match session_registry {
        Some(sessions) => channel.with_sessions(sessions),
        None => channel,
    };
    if let Some(broadcaster) = broadcaster {
        channel.attach_broadcaster(&broadcaster);
    }
    let udp_worker = udp_ingest.map(|ingest| {
        let channel = channel.clone();
        let policy = policy.clone().expect("UDP ingest policy");
        let stop = stop.clone();
        let monitor = monitor.clone();
        thread::spawn(move || {
            ingest.run(channel, policy, stop, monitor, move |id, event| {
                if let Some(cb) = &on_udp_event {
                    cb(id, event);
                }
            });
        })
    });
    let outgoing_socket = Arc::new(std::sync::Mutex::new(None::<std::net::TcpStream>));
    let connector = federation.as_ref().and_then(|f| {
        f.connect.map(|address| {
            let control = outgoing_socket.clone();
            let channel = channel.clone();
            let policy = policy.clone().expect("federation policy");
            let config = f.client.clone();
            let hostname = f.hostname.clone();
            let limits = limits.clone();
            let stop = stop.clone();
            let monitor = monitor.clone();
            let official_v2 = f.official_v2;
            let peer = f.peer.clone();
            let on_peer_event = on_peer_event.clone();
            thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    if let Ok(socket) =
                        std::net::TcpStream::connect_timeout(&address, limits.handshake_timeout)
                    {
                        let _connection = monitor.connection();
                        *control.lock().unwrap() = socket.try_clone().ok();
                        if stop.load(Ordering::Acquire) {
                            let _ = socket.shutdown(Shutdown::Both);
                        }
                        let connected = if official_v2 {
                            crate::federation_v2::connect(
                                socket,
                                config.clone(),
                                hostname.clone(),
                                peer.clone(),
                                limits.clone(),
                            )
                            .map(|(stream, identity)| {
                                (crate::federation::Stream::Official(stream), identity)
                            })
                        } else {
                            crate::federation::connect(
                                socket,
                                config.clone(),
                                hostname.clone(),
                                &limits,
                            )
                        };
                        match connected {
                            Ok((stream, identity)) => {
                                let _ = channel.receive_peer(
                                    stream,
                                    identity,
                                    &policy,
                                    &limits,
                                    |id, event| {
                                        if let Some(cb) = &on_peer_event {
                                            cb(id, event);
                                        }
                                    },
                                );
                            }
                            Err(_) => monitor.update(|s| s.authentication_rejected += 1),
                        }
                        control.lock().unwrap().take();
                    }
                    let retry = Instant::now() + Duration::from_secs(1);
                    while !stop.load(Ordering::Acquire) && Instant::now() < retry {
                        thread::sleep(Duration::from_millis(25));
                    }
                }
            })
        })
    });
    // The single connector reserves one slot, including while it is retrying.
    let incoming_limit = limits.connections - usize::from(connector.is_some());
    let mut sessions: Vec<(std::net::TcpStream, thread::JoinHandle<()>)> = Vec::new();
    monitor.update(|s| {
        s.ready = !stop.load(Ordering::Acquire);
        s.connection_limit = limits.connections;
    });
    monitor.emit();
    let mut last_report = Instant::now();
    let result = 'serving: loop {
        if last_report.elapsed() >= Duration::from_secs(1) {
            monitor.emit();
            last_report = Instant::now();
        }
        let mut index = 0;
        while index < sessions.len() {
            if sessions[index].1.is_finished() {
                let (_, worker) = sessions.swap_remove(index);
                let _ = worker.join();
            } else {
                index += 1;
            }
        }
        if stop.load(Ordering::Acquire) {
            break Ok(());
        }
        // Alternate the two listeners so busy client ingress cannot starve peers.
        for peer_ingress in [false, true] {
            let acceptor = if peer_ingress {
                match &federation {
                    Some(f) => &f.listener,
                    None => continue,
                }
            } else {
                &listener
            };
            match acceptor.accept() {
                Ok((socket, _)) => {
                    if peer_ingress && federation.as_ref().is_some_and(|f| f.official_v2) {
                        // This mode initiates the two RPCs; it does not expose a gRPC server.
                        let _ = socket.shutdown(Shutdown::Both);
                        continue;
                    }
                    if let Err(error) = socket.set_nonblocking(false) {
                        break 'serving Err(error);
                    }
                    if sessions.len() >= incoming_limit {
                        monitor.update(|s| s.capacity_rejected += 1);
                        let _ = socket.shutdown(Shutdown::Both);
                        continue;
                    }
                    let control = match socket.try_clone() {
                        Ok(control) => control,
                        Err(error) => break 'serving Err(error),
                    };
                    let channel = channel.clone();
                    let config = if peer_ingress {
                        federation.as_ref().unwrap().server.clone()
                    } else {
                        tls_config.clone()
                    };
                    let policy = policy.clone();
                    let limits = limits.clone();
                    let on_event = on_event.clone();
                    let on_peer_event = on_peer_event.clone();
                    let connection = monitor.connection();
                    let peer_monitor = monitor.clone();
                    let worker = thread::spawn(move || {
                        let _connection = connection;
                        let result = if peer_ingress {
                            crate::listener::authenticate_with_timeout(
                                socket,
                                config,
                                limits.handshake_timeout,
                            )
                            .inspect_err(|_| {
                                peer_monitor.update(|s| s.authentication_rejected += 1)
                            })
                            .and_then(|(stream, id)| {
                                channel.receive_peer(
                                    crate::federation::Stream::Server(stream),
                                    id,
                                    policy.as_ref().unwrap(),
                                    &limits,
                                    |peer_id, event| {
                                        if let Some(cb) = &on_peer_event {
                                            cb(peer_id, event);
                                        }
                                    },
                                )
                            })
                        } else {
                            channel.receive_with_limits(
                                socket,
                                config,
                                policy.as_ref(),
                                &limits,
                                |id, event| {
                                    if let Some(cb) = &on_event {
                                        cb(id, event);
                                    }
                                },
                            )
                        };
                        if result.is_err() {
                            eprintln!(
                                "Session closed: protocol, transport or authorization failure"
                            );
                        }
                    });
                    sessions.push((control, worker));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) => break 'serving Err(error),
            }
        }
    };
    stop.store(true, Ordering::Release);
    if let Some(worker) = udp_worker {
        let _ = worker.join();
    }
    if let Some(socket) = outgoing_socket.lock().unwrap().as_ref() {
        let _ = socket.shutdown(Shutdown::Both);
    }
    if let Some(connector) = connector {
        let _ = connector.join();
    }
    monitor.update(|s| s.ready = false);
    monitor.emit();
    drop(listener);
    for (socket, _) in &sessions {
        let _ = socket.shutdown(Shutdown::Both);
    }
    for (_, worker) in sessions {
        let _ = worker.join();
    }
    monitor.emit();
    result
}
