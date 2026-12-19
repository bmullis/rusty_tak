//! Aggregate process-local monitoring, deliberately without peer or event data.
use std::{
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_HEALTH_CONNECTIONS: usize = 8;
const MAX_HEALTH_REQUEST_BYTES: usize = 4 * 1024;
const HEALTH_IO_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub ready: bool,
    pub connection_limit: usize,
    pub connections: u64,
    pub sessions: u64,
    pub accepted: u64,
    pub closed: u64,
    pub capacity_rejected: u64,
    pub authentication_rejected: u64,
    pub authorization_rejected: u64,
    pub deliveries: u64,
    pub delivered: u64,
    pub dropped: u64,
    pub pending: u64,
}

impl std::fmt::Display for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "monitor_v1 ready={} connection_limit={} connections={} sessions={} accepted={} closed={} capacity_rejected={} authentication_rejected={} authorization_rejected={} deliveries={} delivered={} dropped={} pending={}",
            self.ready,
            self.connection_limit,
            self.connections,
            self.sessions,
            self.accepted,
            self.closed,
            self.capacity_rejected,
            self.authentication_rejected,
            self.authorization_rejected,
            self.deliveries,
            self.delivered,
            self.dropped,
            self.pending
        )
    }
}

/// One fresh handle per listener run. Snapshots are internally consistent.
#[derive(Clone, Default)]
pub struct Monitor(Arc<Mutex<Snapshot>>);

impl Monitor {
    pub fn snapshot(&self) -> Snapshot {
        *self.0.lock().unwrap()
    }
    pub(crate) fn update(&self, update: impl FnOnce(&mut Snapshot)) {
        update(&mut self.0.lock().unwrap());
    }
    pub(crate) fn emit(&self) {
        let _ = writeln!(std::io::stderr().lock(), "{}", self.snapshot());
    }
    pub(crate) fn connection(&self) -> Connection {
        self.update(|s| {
            s.connections += 1;
            s.accepted += 1;
        });
        Connection(self.clone())
    }
    pub(crate) fn session(&self) -> Session {
        self.update(|s| s.sessions += 1);
        Session(self.clone())
    }
    pub(crate) fn delivery(&self, event: Arc<Vec<u8>>) -> Delivery {
        self.update(|s| {
            s.deliveries += 1;
            s.pending += 1;
        });
        Delivery {
            event,
            monitor: self.clone(),
            delivered: false,
        }
    }
}

pub(crate) struct Connection(Monitor);
impl Drop for Connection {
    fn drop(&mut self) {
        self.0.update(|s| {
            s.connections -= 1;
            s.closed += 1;
        });
    }
}
pub(crate) struct Session(Monitor);
impl Drop for Session {
    fn drop(&mut self) {
        self.0.update(|s| s.sessions -= 1);
    }
}

// Count every attempted recipient delivery exactly once, including queue
// overflow, queued messages discarded on disconnect and failed writes.
pub(crate) struct Delivery {
    pub event: Arc<Vec<u8>>,
    monitor: Monitor,
    delivered: bool,
}
impl Delivery {
    pub fn complete(&mut self) {
        self.delivered = true;
    }
}
impl Drop for Delivery {
    fn drop(&mut self) {
        self.monitor.update(|s| {
            s.pending -= 1;
            if self.delivered {
                s.delivered += 1;
            } else {
                s.dropped += 1;
            }
        });
    }
}

/// Optional loopback-only HTTP/1.1 readiness probe (`GET /readyz`).
///
/// Exposes only the aggregate boolean readiness state from [`Monitor`], never
/// peer identities, addresses, or CoT payloads.
pub struct HealthServer {
    listener: TcpListener,
}

impl HealthServer {
    /// Reject non-loopback bind addresses and bind the local readiness socket.
    pub fn bind(address: SocketAddr) -> io::Result<Self> {
        if !address.ip().is_loopback() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "--health-bind must be an explicit loopback IP address and port",
            ));
        }
        let listener = TcpListener::bind(address).map_err(|e| {
            io::Error::new(
                ErrorKind::InvalidInput,
                format!("bind health probe {address}: {e}"),
            )
        })?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Serve bounded loopback `GET /readyz` probes until `stop` is set.
    pub fn serve(self, monitor: Monitor, stop: Arc<AtomicBool>) -> io::Result<()> {
        let active = Arc::new(AtomicUsize::new(0));
        let mut workers: Vec<thread::JoinHandle<()>> = Vec::new();
        let mut result = Ok(());
        while !stop.load(Ordering::Acquire) {
            workers.retain(|handle| !handle.is_finished());
            match self.listener.accept() {
                Ok((socket, _)) => {
                    if active
                        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                            (n < MAX_HEALTH_CONNECTIONS).then_some(n + 1)
                        })
                        .is_err()
                    {
                        let _ = socket.shutdown(Shutdown::Both);
                        continue;
                    }
                    let monitor = monitor.clone();
                    let active = active.clone();
                    workers.push(thread::spawn(move || {
                        struct Slot(Arc<AtomicUsize>);
                        impl Drop for Slot {
                            fn drop(&mut self) {
                                self.0.fetch_sub(1, Ordering::SeqCst);
                            }
                        }
                        let _slot = Slot(active);
                        handle_health_connection(socket, &monitor);
                    }));
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(err) => {
                    result = Err(err);
                    break;
                }
            }
        }
        drop(self.listener);
        for worker in workers {
            let _ = worker.join();
        }
        result
    }
}

fn handle_health_connection(mut socket: TcpStream, monitor: &Monitor) {
    if socket.set_nonblocking(false).is_err() {
        return;
    }
    let deadline = Instant::now() + HEALTH_IO_TIMEOUT;
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some(pos + 4);
        }
        if buf.len() >= MAX_HEALTH_REQUEST_BYTES {
            break None;
        }
        let Some(left) = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
        else {
            return;
        };
        if socket.set_read_timeout(Some(left)).is_err() {
            return;
        }
        match socket.read(&mut chunk) {
            Ok(0) => break None,
            Ok(n) => {
                let take = n.min(MAX_HEALTH_REQUEST_BYTES - buf.len());
                buf.extend_from_slice(&chunk[..take]);
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    };

    let (status, reason, content_type, extra_headers, body) = match header_end {
        Some(end) => {
            let mut headers = [httparse::EMPTY_HEADER; 32];
            let mut parsed = httparse::Request::new(&mut headers);
            match parsed.parse(&buf[..end]) {
                Ok(httparse::Status::Complete(consumed)) if consumed == end => {
                    match (parsed.method, parsed.path) {
                        (Some(method), Some("/readyz")) => {
                            if method == "GET" {
                                if monitor.snapshot().ready {
                                    (
                                        200,
                                        "OK",
                                        "application/json",
                                        "",
                                        b"{\"ready\":true}\n".as_slice(),
                                    )
                                } else {
                                    (
                                        503,
                                        "Service Unavailable",
                                        "application/json",
                                        "",
                                        b"{\"ready\":false}\n".as_slice(),
                                    )
                                }
                            } else {
                                (
                                    405,
                                    "Method Not Allowed",
                                    "text/plain; charset=utf-8",
                                    "Allow: GET\r\n",
                                    b"method not allowed\n".as_slice(),
                                )
                            }
                        }
                        (Some(_), Some(_)) => (
                            404,
                            "Not Found",
                            "text/plain; charset=utf-8",
                            "",
                            b"not found\n".as_slice(),
                        ),
                        _ => (
                            400,
                            "Bad Request",
                            "text/plain; charset=utf-8",
                            "",
                            b"bad request\n".as_slice(),
                        ),
                    }
                }
                _ => (
                    400,
                    "Bad Request",
                    "text/plain; charset=utf-8",
                    "",
                    b"bad request\n".as_slice(),
                ),
            }
        }
        None => (
            400,
            "Bad Request",
            "text/plain; charset=utf-8",
            "",
            b"bad request\n".as_slice(),
        ),
    };

    let _ = socket.set_write_timeout(Some(HEALTH_IO_TIMEOUT));
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{extra_headers}Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len(),
    );
    let _ = socket.write_all(response.as_bytes());
    let _ = socket.write_all(body);
    let _ = socket.flush();
    let _ = socket.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http_request(addr: SocketAddr, raw: &str) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn health_server_rejects_non_loopback_bind() {
        for addr in ["0.0.0.0:0", "[::]:0", "192.0.2.10:8090"] {
            let err = HealthServer::bind(addr.parse().unwrap())
                .err()
                .expect("non-loopback bind must fail");
            assert_eq!(err.kind(), ErrorKind::InvalidInput);
            assert!(err.to_string().contains("loopback"), "{err}");
        }
    }

    #[test]
    fn health_server_reports_readiness_and_rejects_unknown_paths_or_methods() {
        let server = HealthServer::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = server.local_addr().unwrap();
        let monitor = Monitor::default();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_monitor = monitor.clone();
        let thread_stop = stop.clone();
        let handle = thread::spawn(move || server.serve(thread_monitor, thread_stop).unwrap());

        let unready = http_request(addr, "GET /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(unready.starts_with("HTTP/1.1 503 Service Unavailable\r\n"));
        assert!(unready.ends_with("\r\n\r\n{\"ready\":false}\n"));

        monitor.update(|s| s.ready = true);
        let ready = http_request(addr, "GET /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(ready.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(ready.ends_with("\r\n\r\n{\"ready\":true}\n"));

        let missing = http_request(addr, "GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(missing.starts_with("HTTP/1.1 404 Not Found\r\n"));

        let method = http_request(addr, "POST /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(method.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"));
        assert!(method.contains("Allow: GET\r\n"));

        monitor.update(|s| s.ready = false);
        let draining = http_request(addr, "GET /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(draining.starts_with("HTTP/1.1 503 Service Unavailable\r\n"));

        stop.store(true, Ordering::Release);
        handle.join().unwrap();
    }
}
