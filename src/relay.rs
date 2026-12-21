//! Bounded relay sessions with durable directional channel authorization.
use crate::federation::{Peer as FederationPeer, Stream};
use crate::{
    device, encoding, listener,
    server::Limits,
    shared_point::{RemovalReplay, now_ms},
};
use rustls::ServerConfig;
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

type Tls = Arc<Mutex<Stream>>;

// ATAK can connect before its StateSaver restores archived shapes and routes.
const OBJECT_REMOVAL_RETRY_DELAY: Duration = Duration::from_secs(5);
const LIVE_BURST: usize = 4;

// Give replay one attempt after a burst of live frames, then check the live
// queue again even if the replay attempt found an unauthorized item.
fn next_outbound<T>(
    incoming: &mpsc::Receiver<T>,
    consecutive_live: &mut usize,
    replay: &mut Option<impl FnMut() -> (Option<T>, Option<Instant>)>,
    connected: impl Fn() -> bool,
) -> Option<T> {
    loop {
        let Some(next_replay) = replay.as_mut() else {
            return incoming.recv().ok();
        };
        if *consecutive_live < LIVE_BURST {
            match incoming.try_recv() {
                Ok(delivery) => {
                    *consecutive_live += 1;
                    return Some(delivery);
                }
                Err(mpsc::TryRecvError::Disconnected) => return None,
                Err(mpsc::TryRecvError::Empty) => (),
            }
        } else if !connected() {
            // On replay's turn we bypass try_recv, which normally detects
            // when the session has been removed and its sender dropped.
            return None;
        }
        *consecutive_live = 0;
        let (delivery, wake_at) = next_replay();
        if delivery.is_some() {
            return delivery;
        }
        let Some(deadline) = wake_at else {
            *replay = None;
            return incoming.recv().ok();
        };
        match incoming.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(delivery) => {
                *consecutive_live = 1;
                return Some(delivery);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

/// Which policy check the recipient's writer applies just before writing.
pub(crate) enum Route {
    /// A reply to this session only, such as a heartbeat echo.
    Session,
    /// Relayed from another authenticated sender: any common channel.
    Relay(String),
    /// A shared point or its removal: the recipient's current receive grant
    /// on the point's channel and, for the point itself, that it is active.
    Point(crate::shared_point::Delivery),
    /// A persisted active emergency replayed to a joining session: rechecked
    /// just before writing for current receive grant and active non-expired state.
    Emergency(crate::emergency::Delivery),
    /// A server-originated single-channel event (such as browser GeoChat):
    /// rechecked just before writing for current receive grant on the channel.
    Channel(String),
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

/// Public snapshot of one active authenticated mTLS CoT session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSession {
    pub session_id: String,
    pub device_id: String,
    pub callsign: Option<String>,
    pub encoding: &'static str,
    pub connected_at_ms: i64,
    pub last_activity_at_ms: Option<i64>,
}

struct LiveSessionEntry {
    info: LiveSession,
    peer_id: u64,
    members: Arc<Mutex<Members>>,
    socket: TcpStream,
}

/// Thread-safe registry of currently active authenticated mTLS CoT sessions.
#[derive(Clone, Default)]
pub struct SessionRegistry(Arc<Mutex<HashMap<String, LiveSessionEntry>>>);

impl SessionRegistry {
    /// Snapshot all active sessions ordered newest-connected first (then by session ID).
    pub fn list(&self) -> Vec<LiveSession> {
        let guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut sessions: Vec<LiveSession> = guard.values().map(|e| e.info.clone()).collect();
        sessions.sort_by(|a, b| {
            b.connected_at_ms
                .cmp(&a.connected_at_ms)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        sessions
    }

    /// Cleanly force-disconnect a single active session without disabling its device certificate.
    /// Returns the disconnected session info if found, or `None` if no such active session exists.
    pub fn disconnect(&self, session_id: &str) -> Option<LiveSession> {
        let entry = {
            let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(session_id)?
        };
        entry
            .members
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .peers
            .remove(&entry.peer_id);
        let _ = entry.socket.shutdown(Shutdown::Both);
        Some(entry.info)
    }

    fn register(
        &self,
        session_id: String,
        device_id: String,
        peer_id: u64,
        members: Arc<Mutex<Members>>,
        socket: TcpStream,
    ) -> SessionGuard {
        let info = LiveSession {
            session_id: session_id.clone(),
            device_id,
            callsign: None,
            encoding: "xml",
            connected_at_ms: now_ms(),
            last_activity_at_ms: None,
        };
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            session_id.clone(),
            LiveSessionEntry {
                info,
                peer_id,
                members,
                socket,
            },
        );
        SessionGuard {
            registry: self.clone(),
            session_id,
        }
    }

    fn set_encoding(&self, session_id: &str, encoding: &'static str) {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get_mut(session_id) {
            entry.info.encoding = encoding;
        }
    }

    fn record_activity(&self, session_id: &str, callsign: Option<String>) {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get_mut(session_id) {
            entry.info.last_activity_at_ms = Some(now_ms());
            if let Some(cs) = callsign {
                entry.info.callsign = Some(cs);
            }
        }
    }
}

struct SessionGuard {
    registry: SessionRegistry,
    session_id: String,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        let mut guard = self.registry.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&self.session_id);
    }
}

/// Shared by all connections to a listener. Reconnect replay comes from the
/// local point and emergency stores, while ordinary and federated events are
/// relayed live.
#[derive(Clone, Default)]
pub struct Channel(
    Arc<Mutex<Members>>,
    crate::monitor::Monitor,
    Option<FederationPeer>,
    Option<Arc<crate::shared_point::Points>>,
    Option<Arc<crate::emergency::Store>>,
    SessionRegistry,
    Option<crate::federation::Telemetry>,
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

    /// Queue a server-originated single-channel event (such as browser GeoChat)
    /// for every connected session currently authorized to receive on `channel`.
    /// The session writer rechecks that receive grant just before writing.
    pub(crate) fn publish_channel(
        &self,
        store: &device::Store,
        channel: &str,
        event: Arc<Vec<u8>>,
    ) {
        let mut members = self.members.lock().unwrap();
        members.peers.retain(|_, peer| {
            let recipient = device::identity(&peer.identity);
            if !channel_allowed(store, self.federation.as_ref(), &recipient, channel)
                .unwrap_or(false)
            {
                return true;
            }
            if peer
                .outgoing
                .try_send((
                    Route::Channel(channel.to_owned()),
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

/// Thread-safe handle allowing the browser map listener to publish strictly
/// channel-scoped events (such as TOC GeoChat) into the live CoT relay.
#[derive(Clone, Default)]
pub struct Broadcaster(Arc<OnceLock<Hub>>);

impl Broadcaster {
    pub(crate) fn attach(&self, hub: Hub) {
        let _ = self.0.set(hub);
    }

    /// Queue a single-channel CoT event for every connected peer currently
    /// authorized to receive on `channel`.
    pub fn publish_channel(&self, store: &device::Store, channel: &str, event: Arc<Vec<u8>>) {
        if let Some(hub) = self.0.get() {
            hub.publish_channel(store, channel, event);
        }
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
        Self(
            Arc::default(),
            monitor,
            None,
            None,
            None,
            SessionRegistry::default(),
            None,
        )
    }

    /// Attach a shared live-session registry for Admin Console visibility and force-disconnect.
    pub(crate) fn with_sessions(mut self, sessions: SessionRegistry) -> Self {
        self.5 = sessions;
        self
    }

    /// Access the live-session registry for this relay channel.
    pub fn sessions(&self) -> SessionRegistry {
        self.5.clone()
    }

    /// Attach a shared broadcaster handle so browser GeoChat can publish into
    /// connected sessions strictly scoped to a single channel.
    pub(crate) fn attach_broadcaster(&self, broadcaster: &Broadcaster) {
        broadcaster.attach(Hub {
            members: self.0.clone(),
            monitor: self.1.clone(),
            federation: self.2.clone(),
        });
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

    /// Persist active CoT emergency alerts and replay authorized non-expired
    /// emergencies to each session as it joins or reconnects.
    pub(crate) fn with_emergencies(mut self, emergencies: Arc<crate::emergency::Store>) -> Self {
        self.4 = Some(emergencies);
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

    pub(crate) fn federated(
        monitor: crate::monitor::Monitor,
        peer: FederationPeer,
        telemetry: crate::federation::Telemetry,
    ) -> Self {
        Self(
            Arc::default(),
            monitor,
            Some(peer),
            None,
            None,
            SessionRegistry::default(),
            Some(telemetry),
        )
    }

    pub(crate) fn receive_peer(
        &self,
        stream: Stream,
        identity: Vec<u8>,
        policy: &device::Store,
        limits: &Limits,
        on_event: impl FnMut(&[u8], &[u8]),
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
        self.authenticated(stream, identity, Some(policy), limits, audit, on_event)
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
        let pinned_peer = self
            .2
            .as_ref()
            .zip(device_id.as_ref())
            .is_some_and(|(peer, id)| peer.identity == *id);
        let mut limits = limits.clone();
        if pinned_peer {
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
        let registry_socket = socket.try_clone()?;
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
        let emergencies = self.4.clone();
        let monitor = self.1.clone();
        let session_device_id = device::identity(&identity);
        let id = {
            let mut members = self.0.lock().unwrap();
            if pinned_peer && members.peers.values().any(|p| p.identity == identity) {
                audit.record("federation", "duplicate_connection");
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "duplicate federation connection",
                ));
            }
            let id = members.next_id;
            members.next_id += 1;
            members.peers.insert(
                id,
                Peer {
                    identity,
                    outgoing,
                    socket,
                },
            );
            id
        };
        let _live_session = self.5.register(
            audit.session_id().to_owned(),
            session_device_id,
            id,
            self.0.clone(),
            registry_socket,
        );
        let _federation_link = if pinned_peer {
            self.6.as_ref().map(|t| t.connect())
        } else {
            None
        };
        let writer_federation_telemetry = if pinned_peer { self.6.clone() } else { None };
        let writer_members = self.0.clone();
        let writer = std::thread::spawn(move || {
            // Join before reading durable stores so concurrent updates reach
            // this session even if they miss its initial snapshot.
            let mut replay = writer_policy
                .as_ref()
                .filter(|_| points.is_some() || emergencies.is_some())
                .map(|(store, recipient)| {
                    let mut active_emergencies = match emergencies.as_deref() {
                        Some(em) => match em.join_events(store, federation.as_ref(), recipient) {
                            Ok(events) => events.into_iter(),
                            Err(_) => {
                                crate::audit::record("emergency_store", "unavailable", None, None);
                                Vec::new().into_iter()
                            }
                        },
                        None => Vec::new().into_iter(),
                    };
                    let mut retry_at = points
                        .is_some()
                        .then(|| Instant::now() + OBJECT_REMOVAL_RETRY_DELAY);
                    let mut removals = points
                        .is_some()
                        .then(|| RemovalReplay::new(now_ms(), false));
                    let mut active_points = points
                        .as_deref()
                        .map(|p| p.join_events(recipient).into_iter());
                    let points = points.as_deref();
                    let federation = federation.as_ref();
                    move || {
                        if let Some((route, event)) = active_emergencies.next() {
                            return (
                                Some((Route::Emergency(route), monitor.delivery(Arc::new(event)))),
                                None,
                            );
                        }
                        let Some(points) = points else {
                            return (None, None);
                        };
                        let queued =
                            |route, event| (Route::Point(route), monitor.delivery(Arc::new(event)));
                        if let Some((route, event)) =
                            active_points.as_mut().and_then(Iterator::next)
                        {
                            return (Some(queued(route, event)), None);
                        }
                        if removals.is_none() && retry_at.is_some_and(|at| at <= Instant::now()) {
                            retry_at = None;
                            removals = Some(RemovalReplay::new(now_ms(), true));
                        }
                        if let Some(pass) = removals.as_mut() {
                            if let Ok(Some(point)) = pass.next(points) {
                                let allowed =
                                    channel_allowed(store, federation, recipient, &point.channel)
                                        .unwrap_or(false);
                                let delivery = allowed
                                    .then(|| queued(point.delivery(true), point.removal(now_ms())));
                                return (delivery, Some(Instant::now()));
                            }
                            removals = None;
                        }
                        (None, retry_at)
                    }
                });
            let mut consecutive_live = 0;
            let connected = || writer_members.lock().unwrap().peers.contains_key(&id);
            while let Some((route, mut delivery)) =
                next_outbound(&incoming, &mut consecutive_live, &mut replay, connected)
            {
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
                    // Shared points, persistent emergencies, and channel broadcasts exist only with a device store.
                    (None, Route::Point(_) | Route::Emergency(_) | Route::Channel(_)) => Ok(false),
                    (Some((store, recipient)), Route::Channel(ch)) => {
                        channel_allowed(store, federation.as_ref(), recipient, ch)
                    }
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
                    (Some((store, recipient)), Route::Emergency(em)) => {
                        match emergencies.as_deref() {
                            Some(emergencies) => {
                                let mut outcome = Ok(false);
                                for ch in &em.channels {
                                    match channel_allowed(store, federation.as_ref(), recipient, ch)
                                    {
                                        Ok(true) => match emergencies.is_active(&em.uid, ch) {
                                            Ok(true) => {
                                                outcome = Ok(true);
                                                break;
                                            }
                                            Ok(false) => (),
                                            Err(_) => {
                                                crate::audit::record(
                                                    "emergency_store",
                                                    "unavailable",
                                                    None,
                                                    None,
                                                );
                                                outcome = Ok(false);
                                                break;
                                            }
                                        },
                                        Ok(false) => (),
                                        Err(err) => {
                                            outcome = Err(err);
                                            break;
                                        }
                                    }
                                }
                                outcome
                            }
                            None => Ok(false),
                        }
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
                if let Some(telemetry) = &writer_federation_telemetry {
                    telemetry.record_activity();
                }
                delivery.complete();
            }
        });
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
                        self.5.set_encoding(audit.session_id(), "tak-v1");
                    } else {
                        negotiation_deadline = Instant::now() + Duration::from_secs(60);
                    }
                    continue;
                }
                let callsign = extract_callsign(&event);
                self.5.record_activity(audit.session_id(), callsign);
                if pinned_peer && let Some(telemetry) = &self.6 {
                    telemetry.record_activity();
                }
                if let Some(points) = &self.3
                    && points.protects_event_uids(&event, pinned_peer)?
                {
                    audit.record("shared_map_object", "reserved_uid");
                    continue;
                }
                let event = Arc::new(event);
                let heartbeat = is_heartbeat(&event)?;
                if !heartbeat
                    && let Some((emergencies, (store, sender_id))) =
                        self.4.as_deref().zip(policy.zip(device_id.as_deref()))
                {
                    let scope = self
                        .2
                        .as_ref()
                        .filter(|p| p.identity == sender_id)
                        .map(|p| p.channel.as_str());
                    if emergencies
                        .observe_identity(store, sender_id, scope, &event, Some(audit.session_id()))
                        .is_err()
                    {
                        crate::audit::record("emergency_store", "unavailable", None, None);
                        eprintln!("Emergency alert persistence failed");
                    }
                }
                let sender_identity = {
                    let members = self.0.lock().unwrap();
                    let Some(sender) = members.peers.get(&id) else {
                        break;
                    };
                    sender.identity.clone()
                };
                on_event(&sender_identity, &event);
                let mut members = self.0.lock().unwrap();
                let Some(sender) = members.peers.get(&id) else {
                    break;
                };
                if heartbeat {
                    // Client keepalives are local only. Echoing them on both
                    // ends of a peer stream would create an unbounded loop.
                    if pinned_peer {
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
                self.fan_out_locked(&mut members, Some(id), &sender_id, policy, event);
            }
            Ok(())
        })();
        self.0.lock().unwrap().peers.remove(&id);
        let _ = cleanup_socket.shutdown(Shutdown::Both);
        let _ = writer.join();
        result
    }

    /// Relay an event attributed to a verified 64-hex device identity (such as
    /// the loopback-only UDP ingest bridge) across all authorized recipient
    /// sessions. Returns `Ok(false)` when dropped due to a reserved shared map
    /// object UID.
    pub(crate) fn relay_from_identity(
        &self,
        sender_id: &str,
        policy: &device::Store,
        event: Arc<Vec<u8>>,
    ) -> io::Result<bool> {
        if let Some(points) = &self.3
            && points.protects_event_uids(&event, false)?
        {
            crate::audit::record("shared_map_object", "reserved_uid", Some(sender_id), None);
            return Ok(false);
        }
        if is_heartbeat(&event)? {
            return Ok(true);
        }
        if let Some(emergencies) = self.4.as_deref()
            && emergencies
                .observe_identity(policy, sender_id, None, &event, None)
                .is_err()
        {
            crate::audit::record("emergency_store", "unavailable", None, None);
            eprintln!("Emergency alert persistence failed");
        }
        let mut members = self.0.lock().unwrap();
        self.fan_out_locked(&mut members, None, sender_id, Some(policy), event);
        Ok(true)
    }

    fn fan_out_locked(
        &self,
        members: &mut Members,
        exclude: Option<u64>,
        sender_id: &str,
        policy: Option<&device::Store>,
        event: Arc<Vec<u8>>,
    ) {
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
                    sender_id,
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
            if exclude == Some(recipient)
                || peer
                    .outgoing
                    .try_send((
                        Route::Relay(sender_id.to_owned()),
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
}

fn extract_callsign(frame: &[u8]) -> Option<String> {
    let doc = roxmltree::Document::parse(std::str::from_utf8(frame).ok()?).ok()?;
    let root = doc.root_element();
    if !root.has_tag_name("event") {
        return None;
    }
    let raw = root
        .children()
        .find(|n| n.has_tag_name("detail"))?
        .children()
        .find(|n| n.has_tag_name("contact"))?
        .attribute("callsign")?
        .trim();
    if raw.is_empty() {
        return None;
    }
    let sanitized: String = raw.chars().filter(|c| !c.is_control()).take(96).collect();
    (!sanitized.is_empty()).then_some(sanitized)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_replay_and_live_deliveries_both_progress_with_a_ready_queue() {
        let (sender, incoming) = mpsc::sync_channel(1);
        let mut frames = ["active", "initial delete", "delayed delete"].into_iter();
        let mut replay = Some(|| (frames.next(), None));
        let mut consecutive_live = 0;

        sender.try_send("live").unwrap();
        for expected in ["active", "initial delete", "delayed delete"] {
            for _ in 0..LIVE_BURST {
                assert_eq!(
                    next_outbound(&incoming, &mut consecutive_live, &mut replay, || true),
                    Some("live")
                );
                sender.try_send("live").unwrap();
            }
            assert_eq!(
                next_outbound(&incoming, &mut consecutive_live, &mut replay, || true),
                Some(expected)
            );
        }
    }

    #[test]
    fn reconnect_replay_stops_if_the_session_disconnects_at_its_turn() {
        let (sender, incoming) = mpsc::sync_channel(1);
        let mut consecutive_live = LIVE_BURST;
        let mut replay = Some(|| -> (Option<()>, Option<Instant>) {
            panic!("disconnected session attempted replay");
        });

        drop(sender);
        assert_eq!(
            next_outbound(&incoming, &mut consecutive_live, &mut replay, || false),
            None
        );
    }
}
