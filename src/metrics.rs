//! Opt-in loopback-only Prometheus text exposition server (`--metrics-bind`).
//!
//! Exposes aggregate readiness, session, CoT delivery, SSE client, UDP ingest,
//! federation link, and configured store counters in Prometheus text format
//! (`text/plain; version=0.0.4; charset=utf-8`).
//!
//! Strictly excludes device fingerprints, callsigns, coordinates, host paths,
//! and secrets, and never appends to the 500-entry in-memory audit ring on
//! routine scrapes.
use std::{
    fmt::Write as _,
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_METRICS_CONNECTIONS: usize = 8;
const MAX_METRICS_REQUEST_BYTES: usize = 4 * 1024;
const METRICS_IO_TIMEOUT: Duration = Duration::from_secs(2);
const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Aggregate, identity-free runtime handles rendered on `GET /metrics`.
#[derive(Clone, Default)]
pub struct MetricsRegistry {
    pub monitor: crate::monitor::Monitor,
    pub sse_clients: Option<Arc<AtomicUsize>>,
    pub udp_ingest: Option<crate::udp_ingest::Telemetry>,
    pub federation: Option<crate::federation::Telemetry>,
    pub devices: Option<crate::device::Store>,
    pub points: Option<Arc<crate::shared_point::Points>>,
    pub history: Option<crate::history::Store>,
    pub videos: Option<crate::video::Store>,
    pub emergencies: Option<Arc<crate::emergency::Store>>,
    pub geofences: Option<Arc<crate::geofence::Store>>,
    pub missions: Option<crate::mission::Missions>,
    pub packages: Option<crate::package::Store>,
    pub profiles: Option<crate::profile::Store>,
    pub plugins: Option<crate::plugin::Store>,
}

impl MetricsRegistry {
    /// Render all aggregate metrics in Prometheus text exposition format `0.0.4`.
    pub fn render_prometheus(&self) -> String {
        let snap = self.monitor.snapshot();
        let sse_active = self
            .sse_clients
            .as_ref()
            .map_or(0, |counter| counter.load(Ordering::Relaxed));
        let udp = self
            .udp_ingest
            .as_ref()
            .map(crate::udp_ingest::Telemetry::snapshot)
            .unwrap_or_default();
        let fed = self
            .federation
            .as_ref()
            .map(crate::federation::Telemetry::snapshot)
            .unwrap_or_default();

        let stores: [(&'static str, bool, u64); 10] = [
            (
                "devices",
                self.devices.is_some(),
                self.devices
                    .as_ref()
                    .and_then(|s| s.count().ok())
                    .map_or(0, |n| u64::try_from(n).unwrap_or(0)),
            ),
            (
                "points",
                self.points.is_some(),
                self.points
                    .as_ref()
                    .and_then(|s| s.active_count().ok())
                    .map_or(0, |n| u64::try_from(n).unwrap_or(0)),
            ),
            (
                "history",
                self.history.is_some(),
                self.history
                    .as_ref()
                    .and_then(|s| s.status().ok())
                    .map_or(0, |s| s.record_count),
            ),
            (
                "videos",
                self.videos.is_some(),
                self.videos
                    .as_ref()
                    .and_then(|s| s.status().ok())
                    .map_or(0, |s| s.total),
            ),
            (
                "emergencies",
                self.emergencies.is_some(),
                self.emergencies
                    .as_ref()
                    .and_then(|s| s.status().ok())
                    .map_or(0, |(active, _)| active),
            ),
            (
                "geofences",
                self.geofences.is_some(),
                self.geofences
                    .as_ref()
                    .and_then(|s| s.status().ok())
                    .map_or(0, |s| s.rule_count),
            ),
            (
                "missions",
                self.missions.is_some(),
                self.missions
                    .as_ref()
                    .and_then(|s| s.count().ok())
                    .map_or(0, |n| u64::try_from(n).unwrap_or(0)),
            ),
            (
                "packages",
                self.packages.is_some(),
                self.packages
                    .as_ref()
                    .and_then(|s| s.count().ok())
                    .map_or(0, |n| u64::try_from(n).unwrap_or(0)),
            ),
            (
                "profiles",
                self.profiles.is_some(),
                self.profiles
                    .as_ref()
                    .and_then(|s| s.count().ok())
                    .map_or(0, |n| u64::try_from(n).unwrap_or(0)),
            ),
            (
                "plugins",
                self.plugins.is_some(),
                self.plugins
                    .as_ref()
                    .and_then(|s| s.count().ok())
                    .map_or(0, |n| u64::try_from(n).unwrap_or(0)),
            ),
        ];

        let mut out = String::with_capacity(2048);
        let _ = writeln!(
            out,
            "# HELP rusty_tak_ready Whether the Rusty TAK CoT listener is ready to serve (1 = ready, 0 = not ready)."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_ready gauge");
        let _ = writeln!(out, "rusty_tak_ready {}", u8::from(snap.ready));

        let _ = writeln!(
            out,
            "# HELP rusty_tak_connections_active Current active TCP/TLS connections on the CoT listener."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_connections_active gauge");
        let _ = writeln!(out, "rusty_tak_connections_active {}", snap.connections);

        let _ = writeln!(
            out,
            "# HELP rusty_tak_sessions_active Current admitted CoT relay sessions."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_sessions_active gauge");
        let _ = writeln!(out, "rusty_tak_sessions_active {}", snap.sessions);

        let _ = writeln!(
            out,
            "# HELP rusty_tak_connection_limit Configured maximum concurrent connections on the CoT listener."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_connection_limit gauge");
        let _ = writeln!(out, "rusty_tak_connection_limit {}", snap.connection_limit);

        let _ = writeln!(
            out,
            "# HELP rusty_tak_connections_accepted_total Total TCP/TLS connections accepted by the CoT listener."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_connections_accepted_total counter");
        let _ = writeln!(
            out,
            "rusty_tak_connections_accepted_total {}",
            snap.accepted
        );

        let _ = writeln!(
            out,
            "# HELP rusty_tak_connections_closed_total Total TCP/TLS connections closed by the CoT listener."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_connections_closed_total counter");
        let _ = writeln!(out, "rusty_tak_connections_closed_total {}", snap.closed);

        let _ = writeln!(
            out,
            "# HELP rusty_tak_connections_rejected_total Total rejected connections or ingests grouped by reason."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_connections_rejected_total counter");
        let _ = writeln!(
            out,
            "rusty_tak_connections_rejected_total{{reason=\"capacity\"}} {}",
            snap.capacity_rejected
        );
        let _ = writeln!(
            out,
            "rusty_tak_connections_rejected_total{{reason=\"authentication\"}} {}",
            snap.authentication_rejected
        );
        let _ = writeln!(
            out,
            "rusty_tak_connections_rejected_total{{reason=\"authorization\"}} {}",
            snap.authorization_rejected
        );

        let _ = writeln!(
            out,
            "# HELP rusty_tak_cot_deliveries_total Total attempted recipient CoT event deliveries."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_cot_deliveries_total counter");
        let _ = writeln!(out, "rusty_tak_cot_deliveries_total {}", snap.deliveries);

        let _ = writeln!(
            out,
            "# HELP rusty_tak_cot_delivered_total Total completed recipient CoT event deliveries."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_cot_delivered_total counter");
        let _ = writeln!(out, "rusty_tak_cot_delivered_total {}", snap.delivered);

        let _ = writeln!(
            out,
            "# HELP rusty_tak_cot_dropped_total Total dropped recipient CoT event deliveries."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_cot_dropped_total counter");
        let _ = writeln!(out, "rusty_tak_cot_dropped_total {}", snap.dropped);

        let _ = writeln!(
            out,
            "# HELP rusty_tak_cot_pending Current in-flight queued recipient CoT deliveries."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_cot_pending gauge");
        let _ = writeln!(out, "rusty_tak_cot_pending {}", snap.pending);

        let _ = writeln!(
            out,
            "# HELP rusty_tak_sse_clients_active Current active authenticated browser map SSE client streams."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_sse_clients_active gauge");
        let _ = writeln!(out, "rusty_tak_sse_clients_active {sse_active}");

        let _ = writeln!(
            out,
            "# HELP rusty_tak_udp_ingest_configured Whether loopback UDP CoT ingest is configured (1 = configured, 0 = disabled)."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_udp_ingest_configured gauge");
        let _ = writeln!(
            out,
            "rusty_tak_udp_ingest_configured {}",
            u8::from(udp.configured)
        );

        let _ = writeln!(
            out,
            "# HELP rusty_tak_udp_ingest_datagrams_total Total loopback UDP ingest datagrams grouped by outcome."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_udp_ingest_datagrams_total counter");
        let _ = writeln!(
            out,
            "rusty_tak_udp_ingest_datagrams_total{{outcome=\"accepted\"}} {}",
            udp.accepted_count
        );
        let _ = writeln!(
            out,
            "rusty_tak_udp_ingest_datagrams_total{{outcome=\"denied\"}} {}",
            udp.denied_count
        );
        let _ = writeln!(
            out,
            "rusty_tak_udp_ingest_datagrams_total{{outcome=\"malformed\"}} {}",
            udp.malformed_count
        );

        let _ = writeln!(
            out,
            "# HELP rusty_tak_federation_configured Whether pinned federation is configured (1 = configured, 0 = disabled)."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_federation_configured gauge");
        let _ = writeln!(
            out,
            "rusty_tak_federation_configured {}",
            u8::from(fed.configured)
        );

        let _ = writeln!(
            out,
            "# HELP rusty_tak_federation_connected Whether a pinned federation peer link is currently connected (1 = connected, 0 = disconnected)."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_federation_connected gauge");
        let _ = writeln!(
            out,
            "rusty_tak_federation_connected {}",
            u8::from(fed.connected)
        );

        let _ = writeln!(
            out,
            "# HELP rusty_tak_store_configured Whether each optional Rusty TAK store is configured (1 = configured, 0 = disabled)."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_store_configured gauge");
        for (name, configured, _) in stores {
            let _ = writeln!(
                out,
                "rusty_tak_store_configured{{store=\"{name}\"}} {}",
                u8::from(configured)
            );
        }

        let _ = writeln!(
            out,
            "# HELP rusty_tak_store_items Current item count in each configured Rusty TAK store (0 when unconfigured)."
        );
        let _ = writeln!(out, "# TYPE rusty_tak_store_items gauge");
        for (name, _, items) in stores {
            let _ = writeln!(out, "rusty_tak_store_items{{store=\"{name}\"}} {items}");
        }

        out
    }
}

/// Optional loopback-only HTTP/1.1 Prometheus metrics endpoint (`GET /metrics`).
pub struct MetricsServer {
    listener: TcpListener,
}

impl MetricsServer {
    /// Reject non-loopback bind addresses and bind the local metrics socket.
    pub fn bind(address: SocketAddr) -> io::Result<Self> {
        if !address.ip().is_loopback() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "--metrics-bind must be an explicit loopback IP address and port",
            ));
        }
        let listener = TcpListener::bind(address).map_err(|e| {
            io::Error::new(
                ErrorKind::InvalidInput,
                format!("bind metrics listener {address}: {e}"),
            )
        })?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Serve bounded loopback `GET /metrics` scrapes until `stop` is set.
    pub fn serve(self, registry: MetricsRegistry, stop: Arc<AtomicBool>) -> io::Result<()> {
        let active = Arc::new(AtomicUsize::new(0));
        let mut workers: Vec<thread::JoinHandle<()>> = Vec::new();
        let mut result = Ok(());
        while !stop.load(Ordering::Acquire) {
            workers.retain(|handle| !handle.is_finished());
            match self.listener.accept() {
                Ok((socket, _)) => {
                    if active
                        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                            (n < MAX_METRICS_CONNECTIONS).then_some(n + 1)
                        })
                        .is_err()
                    {
                        let _ = socket.shutdown(Shutdown::Both);
                        continue;
                    }
                    let registry = registry.clone();
                    let active = active.clone();
                    workers.push(thread::spawn(move || {
                        struct Slot(Arc<AtomicUsize>);
                        impl Drop for Slot {
                            fn drop(&mut self) {
                                self.0.fetch_sub(1, Ordering::SeqCst);
                            }
                        }
                        let _slot = Slot(active);
                        handle_metrics_connection(socket, &registry);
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

fn handle_metrics_connection(mut socket: TcpStream, registry: &MetricsRegistry) {
    if socket.set_nonblocking(false).is_err() {
        return;
    }
    let deadline = Instant::now() + METRICS_IO_TIMEOUT;
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some(pos + 4);
        }
        if buf.len() >= MAX_METRICS_REQUEST_BYTES {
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
                let take = n.min(MAX_METRICS_REQUEST_BYTES - buf.len());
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
                        (Some(method), Some("/metrics")) => {
                            if method == "GET" {
                                (
                                    200,
                                    "OK",
                                    PROMETHEUS_CONTENT_TYPE,
                                    "",
                                    registry.render_prometheus().into_bytes(),
                                )
                            } else {
                                (
                                    405,
                                    "Method Not Allowed",
                                    "text/plain; charset=utf-8",
                                    "Allow: GET\r\n",
                                    b"method not allowed\n".to_vec(),
                                )
                            }
                        }
                        (Some(_), Some(_)) => (
                            404,
                            "Not Found",
                            "text/plain; charset=utf-8",
                            "",
                            b"not found\n".to_vec(),
                        ),
                        _ => (
                            400,
                            "Bad Request",
                            "text/plain; charset=utf-8",
                            "",
                            b"bad request\n".to_vec(),
                        ),
                    }
                }
                _ => (
                    400,
                    "Bad Request",
                    "text/plain; charset=utf-8",
                    "",
                    b"bad request\n".to_vec(),
                ),
            }
        }
        None => (
            400,
            "Bad Request",
            "text/plain; charset=utf-8",
            "",
            b"bad request\n".to_vec(),
        ),
    };

    let _ = socket.set_write_timeout(Some(METRICS_IO_TIMEOUT));
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{extra_headers}Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len(),
    );
    let _ = socket.write_all(response.as_bytes());
    let _ = socket.write_all(&body);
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
    fn metrics_server_rejects_non_loopback_bind() {
        for addr in [
            "0.0.0.0:0",
            "[::]:0",
            "192.0.2.10:9090",
            "[::ffff:127.0.0.1]:9090",
        ] {
            let err = MetricsServer::bind(addr.parse().unwrap())
                .err()
                .expect("non-loopback bind must fail");
            assert_eq!(err.kind(), ErrorKind::InvalidInput);
            assert!(err.to_string().contains("loopback"), "{err}");
        }
    }

    #[test]
    fn metrics_server_serves_prometheus_format_and_rejects_other_routes() {
        let server = MetricsServer::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = server.local_addr().unwrap();
        let monitor = crate::monitor::Monitor::default();
        monitor.update(|s| {
            s.ready = true;
            s.connection_limit = 64;
            s.connections = 3;
            s.sessions = 2;
            s.accepted = 10;
            s.closed = 7;
            s.capacity_rejected = 1;
            s.authentication_rejected = 2;
            s.authorization_rejected = 3;
            s.deliveries = 20;
            s.delivered = 18;
            s.dropped = 1;
            s.pending = 1;
        });
        let sse = Arc::new(AtomicUsize::new(4));
        let registry = MetricsRegistry {
            monitor,
            sse_clients: Some(sse),
            ..Default::default()
        };
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let handle = thread::spawn(move || server.serve(registry, thread_stop).unwrap());

        let ok = http_request(addr, "GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(ok.starts_with("HTTP/1.1 200 OK\r\n"), "{ok}");
        assert!(
            ok.contains("Content-Type: text/plain; version=0.0.4; charset=utf-8\r\n"),
            "{ok}"
        );
        assert!(ok.contains("Cache-Control: no-store\r\n"), "{ok}");
        assert!(ok.contains("rusty_tak_ready 1\n"), "{ok}");
        assert!(ok.contains("rusty_tak_connections_active 3\n"), "{ok}");
        assert!(ok.contains("rusty_tak_sessions_active 2\n"), "{ok}");
        assert!(ok.contains("rusty_tak_connection_limit 64\n"), "{ok}");
        assert!(
            ok.contains("rusty_tak_connections_rejected_total{reason=\"authorization\"} 3\n"),
            "{ok}"
        );
        assert!(ok.contains("rusty_tak_sse_clients_active 4\n"), "{ok}");
        assert!(
            ok.contains("rusty_tak_store_configured{store=\"devices\"} 0\n"),
            "{ok}"
        );

        let not_found = http_request(addr, "GET /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(not_found.starts_with("HTTP/1.1 404 Not Found\r\n"));

        let bad_method = http_request(addr, "POST /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(bad_method.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"));
        assert!(bad_method.contains("Allow: GET\r\n"));

        stop.store(true, Ordering::Release);
        handle.join().unwrap();
    }
}
