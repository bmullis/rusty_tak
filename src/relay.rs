//! One ephemeral local channel, containing authenticated sessions only.
use crate::{device, encoding, listener, server::Limits};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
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

type Tls = Arc<Mutex<StreamOwned<ServerConnection, TcpStream>>>;

struct Peer {
    // Retain the authenticated identity independently of untrusted event UIDs.
    identity: Vec<u8>,
    outgoing: mpsc::SyncSender<crate::monitor::Delivery>,
    socket: TcpStream,
}

#[derive(Default)]
struct Members {
    next_id: u64,
    peers: HashMap<u64, Peer>,
}

/// Shared by all connections to a listener. Events are never retained for replay.
#[derive(Clone, Default)]
pub struct Channel(Arc<Mutex<Members>>, crate::monitor::Monitor);

impl Channel {
    pub(crate) fn monitored(monitor: crate::monitor::Monitor) -> Self {
        Self(Arc::default(), monitor)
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
        mut on_event: impl FnMut(&[u8], &[u8]),
    ) -> io::Result<()> {
        limits.validate()?;
        let mut audit = crate::audit::Session::new();
        let (mut stream, identity) =
            listener::authenticate_with_timeout(socket, config, limits.handshake_timeout)
                .inspect_err(|_| {
                    audit.record("authentication", "rejected");
                    self.1.update(|s| s.authentication_rejected += 1);
                })?;
        audit.authenticated(&identity);
        stream.sock.set_write_timeout(Some(limits.write_timeout))?;
        let _authorization = policy
            .map(|store| store.watch(&identity, &stream.sock))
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
            .sock
            .set_read_timeout(Some(Duration::from_millis(25)))?;
        let socket = stream.sock.try_clone()?;
        let cleanup_socket = socket.try_clone()?;
        let (outgoing, incoming) =
            mpsc::sync_channel::<crate::monitor::Delivery>(limits.recipient_queue);
        let tls = Arc::new(Mutex::new(stream));
        let writer_tls = tls.clone();
        let writer_policy = policy.cloned().zip(device_id.clone());
        let protobuf = Arc::new(AtomicBool::new(false));
        let writer_protobuf = protobuf.clone();
        let frame_limit = limits.frame_bytes;
        let writer = std::thread::spawn(move || {
            while let Ok(mut delivery) = incoming.recv() {
                let mut stream = writer_tls.lock().unwrap();
                if writer_policy
                    .as_ref()
                    .is_some_and(|(store, id)| store.authorize(id).is_err())
                {
                    let _ = stream.sock.shutdown(Shutdown::Both);
                    break;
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
                    let _ = stream.sock.shutdown(Shutdown::Both);
                    break;
                }
                delivery.complete();
            }
        });
        let id = {
            let mut members = self.0.lock().unwrap();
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
        let deadline = Arc::new(Mutex::new(Instant::now() + limits.frame_timeout));
        let result = (|| {
            let mut reader = encoding::Reader::new(
                SessionReader(tls.clone(), deadline.clone()),
                limits.frame_bytes,
            );
            loop {
                *deadline.lock().unwrap() = Instant::now() + limits.frame_timeout;
                let Some(event) = reader.next_event()? else {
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
                let event = Arc::new(event);
                let mut members = self.0.lock().unwrap();
                let Some(sender) = members.peers.get(&id) else {
                    break;
                };
                on_event(&sender.identity, &event);
                // Never block a sender on another peer's network writes. A
                // full or closed queue removes only that recipient.
                members.peers.retain(|&recipient, peer| {
                    if recipient == id
                        || peer
                            .outgoing
                            .try_send(self.1.delivery(event.clone()))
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

struct SessionReader(Tls, Arc<Mutex<Instant>>);

impl Read for SessionReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let deadline = *self.1.lock().unwrap();
        loop {
            if Instant::now() >= deadline {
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
                    ) && Instant::now() < deadline =>
                {
                    // Release the mutex between reads so pending writes proceed.
                    std::thread::sleep(Duration::from_millis(1));
                }
                other => return other,
            }
        }
    }
}
