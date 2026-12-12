//! Bounded relay sessions with durable directional channel authorization.
use crate::federation::{Peer as FederationPeer, Stream};
use crate::{device, encoding, listener, server::Limits};
use rustls::ServerConfig;
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

type Tls = Arc<Mutex<Stream>>;

// ATAK can connect before its StateSaver restores archived shapes and routes.
const OBJECT_REMOVAL_RETRY_DELAY: Duration = Duration::from_secs(5);

/// Which policy check the recipient's writer applies just before writing.
pub(crate) enum Route {
    /// A reply to this session only, such as a heartbeat echo.
    Session,
    /// Relayed from another authenticated sender: any common channel.
    Relay(String),
    /// A shared point or its removal: the recipient's current receive grant
    /// on the point's channel and, for the point itself, that it is active.
    Point(crate::shared_point::Delivery),
}

type Outgoing = mpsc::SyncSender<(Route, crate::monitor::Delivery)>;

struct Peer {
    // Retain the authenticated identity independently of untrusted event UIDs.
    identity: Vec<u8>,
    outgoing: Outgoing,
    socket: TcpStream,
}

#[derive(Default)]
struct Members {
    next_id: u64,
    peers: HashMap<u64, Peer>,
}

/// Shared by all connections to a listener. Relayed events are never retained
/// for replay; only active shared points are replayed to a joining session.
#[derive(Clone, Default)]
pub struct Channel(
    Arc<Mutex<Members>>,
    crate::monitor::Monitor,
    Option<FederationPeer>,
    Option<Arc<crate::shared_point::Points>>,
);

/// Server-originated delivery into the live sessions of one listener.
#[derive(Clone)]
pub(crate) struct Hub {
    members: Arc<Mutex<Members>>,
    monitor: crate::monitor::Monitor,
    federation: Option<FederationPeer>,
}

impl Hub {
    /// Queue an event for every session that can currently receive on the
    /// point's channel. The writer checks again before writing.
    pub(crate) fn publish(
        &self,
        store: &device::Store,
        point: crate::shared_point::Delivery,
        event: Arc<Vec<u8>>,
    ) {
        let mut members = self.members.lock().unwrap();
        members.peers.retain(|_, peer| {
            let recipient = device::identity(&peer.identity);
            if !channel_allowed(store, self.federation.as_ref(), &recipient, &point.channel)
                .unwrap_or(false)
            {
                return true;
            }
            if peer
                .outgoing
                .try_send((
                    Route::Point(point.clone()),
                    self.monitor.delivery(event.clone()),
                ))
                .is_ok()
            {
                true
            } else {
                let _ = peer.socket.shutdown(Shutdown::Both);
                false
            }
        });
    }
}

/// A federation peer receives server-originated events only for its own channel.
fn channel_allowed(
    store: &device::Store,
    federation: Option<&FederationPeer>,
    recipient: &str,
    channel: &str,
) -> io::Result<bool> {
    if federation.is_some_and(|p| p.identity == recipient && p.channel != channel) {
        return Ok(false);
    }
    Ok(store.channel_grant(recipient, channel)?.1)
}

impl Channel {
    pub(crate) fn monitored(monitor: crate::monitor::Monitor) -> Self {
        Self(Arc::default(), monitor, None, None)
    }

    /// Deliver shared points created in the browser and replay active ones to
    /// each session as it joins.
    pub(crate) fn with_points(mut self, points: Arc<crate::shared_point::Points>) -> Self {
        points.attach(Hub {
            members: self.0.clone(),
            monitor: self.1.clone(),
            federation: self.2.clone(),
        });
        self.3 = Some(points);
        self
    }

    /// Join only after certificate verification; exclude the sending session,
    /// not other sessions that happen to use the same certificate or event UID.
    pub fn receive(
        &self,
        socket: TcpStream,
        config: Arc<ServerConfig>,
        policy: Option<&device::Store>,
        on_event: impl FnMut(&[u8], &[u8]),
    ) -> io::Result<()> {
        self.receive_with_limits(socket, config, policy, &Limits::default(), on_event)
    }

    pub fn receive_with_limits(
        &self,
        socket: TcpStream,
        config: Arc<ServerConfig>,
        policy: Option<&device::Store>,
        limits: &Limits,
        on_event: impl FnMut(&[u8], &[u8]),
    ) -> io::Result<()> {
        limits.validate()?;
        let audit = crate::audit::Session::new();
        let (stream, identity) =
            listener::authenticate_with_timeout(socket, config, limits.handshake_timeout)
                .inspect_err(|_| {
                    audit.record("authentication", "rejected");
                    self.1.update(|s| s.authentication_rejected += 1);
                })?;
        if self
            .2
            .as_ref()
            .is_some_and(|p| p.identity == device::identity(&identity))
        {
            audit.record("authorization", "reserved_peer");
            self.1.update(|s| s.authorization_rejected += 1);
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "peer identity reserved for federation listener",
            ));
        }
        self.authenticated(
            Stream::Server(stream),
            identity,
            policy,
            limits,
            audit,
            on_event,
        )
    }

    pub(crate) fn federated(monitor: crate::monitor::Monitor, peer: FederationPeer) -> Self {
        Self(Arc::default(), monitor, Some(peer), None)
    }

    pub(crate) fn receive_peer(
        &self,
        stream: Stream,
        identity: Vec<u8>,
        policy: &device::Store,
        limits: &Limits,
    ) -> io::Result<()> {
        let mut audit = crate::audit::Session::new();
        audit.authenticated(&identity);
        self.2
            .as_ref()
            .expect("federation configured")
            .verify(&identity)
            .inspect_err(|_| {
                audit.record("authorization", "unconfigured_peer");
                self.1.update(|s| s.authorization_rejected += 1);
            })?;
        self.authenticated(stream, identity, Some(policy), limits, audit, |_, _| {})
    }

    fn authenticated(
        &self,
        mut stream: Stream,
        identity: Vec<u8>,
        policy: Option<&device::Store>,
        limits: &Limits,
        mut audit: crate::audit::Session,
        mut on_event: impl FnMut(&[u8], &[u8]),
    ) -> io::Result<()> {
        audit.authenticated(&identity);
        stream
            .socket()
            .set_write_timeout(Some(limits.write_timeout))?;
        let _authorization = policy
            .map(|store| store.watch(&identity, stream.socket()))
            .transpose()
            .inspect_err(|_| {
                audit.record("authorization", "rejected");
                self.1.update(|s| s.authorization_rejected += 1);
            })?;
        audit.record(
            "authorization",
            if policy.is_some() {
                "allowed"
            } else {
                "ca_only"
            },
        );
        audit.open();
        let _session = self.1.session();
        let device_id = policy.map(|_| device::identity(&identity));
        let mut limits = limits.clone();
        if self
            .2
            .as_ref()
            .is_some_and(|p| p.identity == device::identity(&identity))
        {
            limits.tak_v1 = false;
        }
        let mut random = [0u8; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
            .map_err(|_| io::Error::other("negotiation identity generation failed"))?;
        let negotiation_uid: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let mut negotiation_deadline = Instant::now() + Duration::from_secs(60);
        if limits.tak_v1 {
            stream.write_all(&encoding::control(&negotiation_uid, None))?;
            stream.flush()?;
        }
        // Let the writer acquire the TLS state while the reader is idle. The
        // adapter below hides these short timeouts from the framing parser.
        stream
            .socket()
            .set_read_timeout(Some(Duration::from_millis(25)))?;
        let socket = stream.socket().try_clone()?;
        let cleanup_socket = socket.try_clone()?;
        let (outgoing, incoming) =
            mpsc::sync_channel::<(Route, crate::monitor::Delivery)>(limits.recipient_queue);
        let tls = Arc::new(Mutex::new(stream));
        let writer_tls = tls.clone();
        let writer_policy = policy.cloned().zip(device_id.clone());
        let protobuf = Arc::new(AtomicBool::new(false));
        let writer_protobuf = protobuf.clone();
        let frame_limit = limits.frame_bytes;
        let federation = self.2.clone();
        let points = self.3.clone();
        let monitor = self.1.clone();
        let writer = std::thread::spawn(move || {
            let mut retry_at = points
                .as_ref()
                .zip(writer_policy.as_ref())
                .map(|_| Instant::now() + OBJECT_REMOVAL_RETRY_DELAY);
            let mut retries = Vec::new().into_iter();
            let deliveries = std::iter::from_fn(|| {
                loop {
                    if let Some((route, event)) = retries.next() {
                        return Some((Route::Point(route), monitor.delivery(Arc::new(event))));
                    }
                    let Some(deadline) = retry_at else {
                        return incoming.recv().ok();
                    };
                    let wait = deadline.saturating_duration_since(Instant::now());
                    if wait.is_zero() {
                        retry_at = None;
                        if let (Some(points), Some((_, recipient))) = (&points, &writer_policy) {
                            retries = points.retry_object_removals(recipient).into_iter();
                        }
                        continue;
                    }
                    match incoming.recv_timeout(wait) {
                        Ok(delivery) => return Some(delivery),
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                    }
                }
            });
            for (route, mut delivery) in deliveries {
                let mut stream = writer_tls.lock().unwrap();
                if writer_policy
                    .as_ref()
                    .is_some_and(|(store, id)| store.authorize(id).is_err())
                {
                    let _ = stream.socket().shutdown(Shutdown::Both);
                    break;
                }
                let allowed = match (&writer_policy, &route) {
                    (_, Route::Session) => Ok(true),
                    (None, Route::Relay(_)) => Ok(true),
                    // Shared points exist only with a device store.
                    (None, Route::Point(_)) => Ok(false),
                    (Some((store, recipient)), Route::Relay(sender)) => store.can_relay_on(
                        sender,
                        recipient,
                        federation
                            .as_ref()
                            .filter(|p| p.identity == *sender || p.identity == *recipient)
                            .map(|p| p.channel.as_str()),
                    ),
                    (Some((store, recipient)), Route::Point(point)) => {
                        channel_allowed(store, federation.as_ref(), recipient, &point.channel)
                            .and_then(|allowed| match &points {
                                Some(points) if allowed && !point.removal => {
                                    points.is_active(&point.uid)
                                }
                                _ => Ok(allowed),
                            })
                    }
                };
                match allowed {
                    Ok(true) => (),
                    Ok(false) => continue,
                    Err(_) => {
                        let _ = stream.socket().shutdown(Shutdown::Both);
                        break;
                    }
                }
                // Mode is checked under the same TLS lock as the XML response,
                // so a queued event cannot overtake the encoding transition.
                let encoded;
                let bytes = if writer_protobuf.load(Ordering::Acquire) {
                    encoded = match encoding::to_protobuf(&delivery.event, frame_limit) {
                        Ok(frame) => frame,
                        // Legacy XML may lack the fields required by TAK v1.
                        // Drop only that delivery, retaining the recipient.
                        Err(_) => continue,
                    };
                    &encoded
                } else {
                    delivery.event.as_slice()
                };
                if stream
                    .write_all(bytes)
                    .and_then(|()| stream.flush())
                    .is_err()
                {
                    let _ = stream.socket().shutdown(Shutdown::Both);
                    break;
                }
                delivery.complete();
            }
        });
        let id = {
            let mut members = self.0.lock().unwrap();
            if self
                .2
                .as_ref()
                .is_some_and(|p| p.identity == device::identity(&identity))
                && members.peers.values().any(|p| p.identity == identity)
            {
                audit.record("federation", "duplicate_connection");
                drop(outgoing);
                let _ = cleanup_socket.shutdown(Shutdown::Both);
                let _ = writer.join();
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "duplicate federation connection",
                ));
            }
            let id = members.next_id;
            members.next_id += 1;
            let replay = outgoing.clone();
            members.peers.insert(
                id,
                Peer {
                    identity,
                    outgoing,
                    socket,
                },
            );
            (id, replay)
        };
        let (id, replay) = id;
        // Replay after joining, so a point created meanwhile is published to
        // this session as well (clients replace a duplicate by UID). The
        // writer drops a replayed point that was withdrawn in the meantime.
        if let (Some(points), Some(recipient)) = (&self.3, &device_id) {
            for (point, event) in points.join_events(recipient) {
                if replay
                    .send((Route::Point(point), self.1.delivery(Arc::new(event))))
                    .is_err()
                {
                    break;
                }
            }
        }
        drop(replay);
        let deadline = Arc::new(Mutex::new(None));
        let result = (|| {
            let mut reader = encoding::Reader::new(
                SessionReader(tls.clone(), deadline.clone()),
                limits.frame_bytes,
            );
            loop {
                *deadline.lock().unwrap() = None;
                let Some(event) = reader.next_event_with_timing(|started| {
                    *deadline.lock().unwrap() =
                        started.then(|| Instant::now() + limits.frame_timeout);
                })?
                else {
                    break;
                };
                if let Some((store, id)) = policy.zip(device_id.as_ref()) {
                    store.authorize(id)?;
                }
                if limits.tak_v1
                    && !protobuf.load(Ordering::Acquire)
                    && Instant::now() < negotiation_deadline
                    && let Some(supported) = encoding::request(&event)?
                {
                    let mut stream = tls.lock().unwrap();
                    stream.write_all(&encoding::control(&negotiation_uid, Some(supported)))?;
                    stream.flush()?;
                    if supported {
                        protobuf.store(true, Ordering::Release);
                        reader.use_protobuf();
                    } else {
                        negotiation_deadline = Instant::now() + Duration::from_secs(60);
                    }
                    continue;
                }
                if self.3.is_some() && crate::shared_geometry::reserved_event(&event)? {
                    audit.record("shared_map_object", "reserved_uid");
                    continue;
                }
                let event = Arc::new(event);
                let heartbeat = is_heartbeat(&event)?;
                let mut members = self.0.lock().unwrap();
                let Some(sender) = members.peers.get(&id) else {
                    break;
                };
                on_event(&sender.identity, &event);
                if heartbeat {
                    // Client keepalives are local only. Echoing them on both
                    // ends of a peer stream would create an unbounded loop.
                    if self
                        .2
                        .as_ref()
                        .is_some_and(|p| p.identity == device::identity(&sender.identity))
                    {
                        continue;
                    }
                    // OTS 1.7.0 echoes t-x-c-t to this session only. Use the
                    // same bounded, policy-checked writer as channel traffic.
                    sender
                        .outgoing
                        .try_send((Route::Session, self.1.delivery(event)))
                        .map_err(|_| io::Error::other("heartbeat recipient queue unavailable"))?;
                    continue;
                }
                // Never block a sender on another peer's network writes. A
                // full or closed queue removes only that recipient.
                let sender_id = device::identity(&sender.identity);
                members.peers.retain(|&recipient, peer| {
                    if let Some(store) = policy {
                        let recipient_id = device::identity(&peer.identity);
                        let scope = self
                            .2
                            .as_ref()
                            .filter(|p| p.identity == sender_id || p.identity == recipient_id);
                        if self
                            .2
                            .as_ref()
                            .is_some_and(|p| p.identity == sender_id && p.identity == recipient_id)
                        {
                            return true;
                        }
                        match store.can_relay_on(
                            &sender_id,
                            &recipient_id,
                            scope.map(|p| p.channel.as_str()),
                        ) {
                            Ok(true) => (),
                            Ok(false) => return true,
                            Err(_) => {
                                let _ = peer.socket.shutdown(Shutdown::Both);
                                return false;
                            }
                        }
                    }
                    if recipient == id
                        || peer
                            .outgoing
                            .try_send((
                                Route::Relay(sender_id.clone()),
                                self.1.delivery(event.clone()),
                            ))
                            .is_ok()
                    {
                        true
                    } else {
                        let _ = peer.socket.shutdown(Shutdown::Both);
                        false
                    }
                });
            }
            Ok(())
        })();
        self.0.lock().unwrap().peers.remove(&id);
        let _ = cleanup_socket.shutdown(Shutdown::Both);
        let _ = writer.join();
        result
    }
}

fn is_heartbeat(frame: &[u8]) -> io::Result<bool> {
    use quick_xml::{Reader, events::Event};
    let mut reader = Reader::from_reader(frame);
    loop {
        match reader.read_event().map_err(io::Error::other)? {
            Event::Start(root) | Event::Empty(root) => {
                let mut heartbeat = false;
                for attribute in root.attributes() {
                    let attribute = attribute.map_err(io::Error::other)?;
                    if attribute.key.as_ref() == b"type" {
                        heartbeat = attribute
                            .decoded_and_normalized_value(Default::default(), reader.decoder())
                            .map_err(io::Error::other)?
                            == "t-x-c-t";
                    }
                }
                return Ok(heartbeat);
            }
            Event::Eof => return Ok(false),
            _ => (),
        }
    }
}

struct SessionReader(Tls, Arc<Mutex<Option<Instant>>>);

impl Read for SessionReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let deadline = *self.1.lock().unwrap();
        loop {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "CoT frame deadline",
                ));
            }
            let result = self.0.lock().unwrap().read(output);
            match result {
                Err(ref error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    // Release the mutex between reads so pending writes proceed.
                    std::thread::sleep(Duration::from_millis(1));
                }
                other => return other,
            }
        }
    }
}
