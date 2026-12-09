//! One ephemeral local channel, containing authenticated sessions only.
use crate::{CotReader, device, listener};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

type Tls = Arc<Mutex<StreamOwned<ServerConnection, TcpStream>>>;

struct Peer {
    // Retain the authenticated identity independently of untrusted event UIDs.
    identity: Vec<u8>,
    outgoing: mpsc::SyncSender<Arc<Vec<u8>>>,
    socket: TcpStream,
}

#[derive(Default)]
struct Members {
    next_id: u64,
    peers: HashMap<u64, Peer>,
}

/// Shared by all connections to a listener. Events are never retained for replay.
#[derive(Clone, Default)]
pub struct Channel(Arc<Mutex<Members>>);

impl Channel {
    /// Join only after certificate verification; exclude the sending session,
    /// not other sessions that happen to use the same certificate or event UID.
    pub fn receive(
        &self,
        socket: TcpStream,
        config: Arc<ServerConfig>,
        policy: Option<&device::Store>,
        mut on_event: impl FnMut(&[u8], &[u8]),
    ) -> io::Result<()> {
        let mut audit = crate::audit::Session::new();
        let (stream, identity) = listener::authenticate(socket, config).inspect_err(|_| {
            audit.record("authentication", "rejected");
        })?;
        audit.authenticated(&identity);
        let _authorization = policy
            .map(|store| store.watch(&identity, &stream.sock))
            .transpose()
            .inspect_err(|_| {
                audit.record("authorization", "rejected");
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
        let device_id = policy.map(|_| device::identity(&identity));
        // Let the writer acquire the TLS state while the reader is idle. The
        // adapter below hides these short timeouts from the framing parser.
        stream
            .sock
            .set_read_timeout(Some(Duration::from_millis(25)))?;
        let socket = stream.sock.try_clone()?;
        let (outgoing, incoming) = mpsc::sync_channel::<Arc<Vec<u8>>>(16);
        let tls = Arc::new(Mutex::new(stream));
        let writer_tls = tls.clone();
        let writer_policy = policy.cloned().zip(device_id.clone());
        let writer = std::thread::spawn(move || {
            while let Ok(event) = incoming.recv() {
                let mut stream = writer_tls.lock().unwrap();
                if writer_policy
                    .as_ref()
                    .is_some_and(|(store, id)| store.authorize(id).is_err())
                {
                    let _ = stream.sock.shutdown(Shutdown::Both);
                    break;
                }
                if stream
                    .write_all(&event)
                    .and_then(|()| stream.flush())
                    .is_err()
                {
                    let _ = stream.sock.shutdown(Shutdown::Both);
                    break;
                }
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
        let result = (|| {
            for event in CotReader::new(SessionReader(tls.clone())) {
                let event = Arc::new(event?);
                if let Some((store, id)) = policy.zip(device_id.as_ref()) {
                    store.authorize(id)?;
                }
                let mut members = self.0.lock().unwrap();
                let Some(sender) = members.peers.get(&id) else {
                    break;
                };
                on_event(&sender.identity, &event);
                // Never block a sender on another peer's network writes. A
                // full or closed queue removes only that recipient.
                members.peers.retain(|&recipient, peer| {
                    if recipient == id || peer.outgoing.try_send(event.clone()).is_ok() {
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
        let _ = tls.lock().unwrap().sock.shutdown(Shutdown::Both);
        let _ = writer.join();
        result
    }
}

struct SessionReader(Tls);

impl Read for SessionReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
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
