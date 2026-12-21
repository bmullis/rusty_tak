//! Bounded listener lifecycle, independent of credential loading.
use crate::relay::Channel;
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

/// Stops accepting, closes every socket (including handshakes), and joins all
/// session workers before returning. Excess connections are closed before spawn.
pub fn serve(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    policy: Option<crate::device::Store>,
    limits: Limits,
    stop: Arc<AtomicBool>,
    on_event: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
) -> io::Result<()> {
    serve_with_monitor(
        listener,
        config,
        policy,
        limits,
        stop,
        crate::monitor::Monitor::default(),
        on_event,
    )
}

/// Like `serve`, exposing aggregate snapshots through a fresh monitor handle.
/// Emits local stderr snapshots at startup, once per second and during shutdown.
pub fn serve_with_monitor(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    policy: Option<crate::device::Store>,
    limits: Limits,
    stop: Arc<AtomicBool>,
    monitor: crate::monitor::Monitor,
    on_event: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
) -> io::Result<()> {
    serve_with_federation(
        listener, config, policy, limits, stop, monitor, None, None, on_event,
    )
}

/// Optional separate, pinned peer ingress sharing the bounded local relay.
#[allow(clippy::too_many_arguments)]
pub fn serve_with_federation(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    policy: Option<crate::device::Store>,
    limits: Limits,
    stop: Arc<AtomicBool>,
    monitor: crate::monitor::Monitor,
    federation: Option<crate::federation::Federation>,
    points: Option<Arc<crate::shared_point::Points>>,
    on_event: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
) -> io::Result<()> {
    serve_with_udp_ingest(
        listener,
        config,
        policy,
        limits,
        stop,
        monitor,
        federation,
        points,
        None,
        on_event,
        |_, _| {},
    )
}

/// Bounded local relay with optional pinned federation, shared points, and
/// loopback-only UDP CoT ingest bridge.
#[allow(clippy::too_many_arguments)]
pub fn serve_with_udp_ingest(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    policy: Option<crate::device::Store>,
    limits: Limits,
    stop: Arc<AtomicBool>,
    monitor: crate::monitor::Monitor,
    federation: Option<crate::federation::Federation>,
    points: Option<Arc<crate::shared_point::Points>>,
    udp_ingest: Option<crate::udp_ingest::UdpIngest>,
    on_event: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
    on_udp_event: impl Fn(&str, &[u8]) + Send + Sync + 'static,
) -> io::Result<()> {
    serve_with_emergencies(
        listener,
        config,
        policy,
        limits,
        stop,
        monitor,
        federation,
        points,
        udp_ingest,
        None,
        on_event,
        on_udp_event,
    )
}

/// Bounded local relay with optional pinned federation, shared points,
/// loopback-only UDP CoT ingest bridge, and persistent active emergency store.
#[allow(clippy::too_many_arguments)]
pub fn serve_with_emergencies(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    policy: Option<crate::device::Store>,
    limits: Limits,
    stop: Arc<AtomicBool>,
    monitor: crate::monitor::Monitor,
    federation: Option<crate::federation::Federation>,
    points: Option<Arc<crate::shared_point::Points>>,
    udp_ingest: Option<crate::udp_ingest::UdpIngest>,
    emergencies: Option<Arc<crate::emergency::Store>>,
    on_event: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
    on_udp_event: impl Fn(&str, &[u8]) + Send + Sync + 'static,
) -> io::Result<()> {
    serve_with_sessions(
        listener,
        config,
        policy,
        limits,
        stop,
        monitor,
        federation,
        points,
        udp_ingest,
        emergencies,
        None,
        on_event,
        on_udp_event,
    )
}

/// Bounded local relay with optional pinned federation, shared points,
/// loopback-only UDP CoT ingest bridge, persistent active emergency store,
/// and a shared live-session registry for operator visibility and disconnect.
#[allow(clippy::too_many_arguments)]
pub fn serve_with_sessions(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    policy: Option<crate::device::Store>,
    limits: Limits,
    stop: Arc<AtomicBool>,
    monitor: crate::monitor::Monitor,
    federation: Option<crate::federation::Federation>,
    points: Option<Arc<crate::shared_point::Points>>,
    udp_ingest: Option<crate::udp_ingest::UdpIngest>,
    emergencies: Option<Arc<crate::emergency::Store>>,
    session_registry: Option<crate::relay::SessionRegistry>,
    on_event: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
    on_udp_event: impl Fn(&str, &[u8]) + Send + Sync + 'static,
) -> io::Result<()> {
    serve_with_broadcaster(
        listener,
        config,
        policy,
        limits,
        stop,
        monitor,
        federation,
        points,
        udp_ingest,
        emergencies,
        session_registry,
        None,
        on_event,
        on_udp_event,
    )
}

/// Bounded local relay with optional pinned federation, shared points,
/// loopback-only UDP CoT ingest bridge, persistent active emergency store,
/// live-session registry, and a channel broadcaster for browser GeoChat.
#[allow(clippy::too_many_arguments)]
pub fn serve_with_broadcaster(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    policy: Option<crate::device::Store>,
    limits: Limits,
    stop: Arc<AtomicBool>,
    monitor: crate::monitor::Monitor,
    federation: Option<crate::federation::Federation>,
    points: Option<Arc<crate::shared_point::Points>>,
    udp_ingest: Option<crate::udp_ingest::UdpIngest>,
    emergencies: Option<Arc<crate::emergency::Store>>,
    session_registry: Option<crate::relay::SessionRegistry>,
    broadcaster: Option<crate::relay::Broadcaster>,
    on_event: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
    on_udp_event: impl Fn(&str, &[u8]) + Send + Sync + 'static,
) -> io::Result<()> {
    serve_with_peer_events(
        listener,
        config,
        policy,
        limits,
        stop,
        monitor,
        federation,
        points,
        udp_ingest,
        emergencies,
        session_registry,
        broadcaster,
        on_event,
        on_udp_event,
        |_, _| {},
    )
}

/// Bounded local relay with optional pinned federation, shared points,
/// loopback-only UDP CoT ingest bridge, persistent active emergency store,
/// live-session registry, channel broadcaster, and a callback for verified
/// pinned federation peer events (which remain strictly channel-scoped).
#[allow(clippy::too_many_arguments)]
pub fn serve_with_peer_events(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    policy: Option<crate::device::Store>,
    limits: Limits,
    stop: Arc<AtomicBool>,
    monitor: crate::monitor::Monitor,
    federation: Option<crate::federation::Federation>,
    points: Option<Arc<crate::shared_point::Points>>,
    udp_ingest: Option<crate::udp_ingest::UdpIngest>,
    emergencies: Option<Arc<crate::emergency::Store>>,
    session_registry: Option<crate::relay::SessionRegistry>,
    broadcaster: Option<crate::relay::Broadcaster>,
    on_event: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
    on_udp_event: impl Fn(&str, &[u8]) + Send + Sync + 'static,
    on_peer_event: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
) -> io::Result<()> {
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
            ingest.run(channel, policy, stop, monitor, on_udp_event);
        })
    });
    let on_peer_event = Arc::new(on_peer_event);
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
                                    |id, event| on_peer_event(id, event),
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
    let on_event = Arc::new(on_event);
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
                        config.clone()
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
                                    |peer_id, event| on_peer_event(peer_id, event),
                                )
                            })
                        } else {
                            channel.receive_with_limits(
                                socket,
                                config,
                                policy.as_ref(),
                                &limits,
                                |id, event| on_event(id, event),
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
