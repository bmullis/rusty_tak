//! Optional loopback-only UDP CoT XML ingest bridge.
//!
//! Local sensor gateways (ADS-B, AIS, mesh bridges, local scripts) can send
//! single CoT XML datagrams to an explicit loopback UDP address. Every datagram
//! is attributed to an operator-configured device identity in `--device-store`,
//! authorized fail-closed per datagram, parsed as a single bounded CoT XML
//! `<event>`, and relayed strictly across that identity's authorized `send`
//! channels.
use crate::{CotReader, device, monitor::Monitor, relay::Channel};
use std::{
    io::{self, Cursor, ErrorKind},
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

/// Maximum accepted UDP datagram payload in bytes (64 KiB).
pub const MAX_DATAGRAM_BYTES: usize = 64 * 1024;

const READ_TIMEOUT: Duration = Duration::from_millis(50);

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message.into())
}

/// Snapshot of loopback UDP CoT ingest configuration and live counters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TelemetrySnapshot {
    pub configured: bool,
    pub bind_addr: Option<String>,
    pub identity: Option<String>,
    pub accepted_count: u64,
    pub denied_count: u64,
    pub malformed_count: u64,
    pub last_accepted_at_ms: Option<i64>,
}

/// Thread-safe handle to loopback UDP CoT ingest telemetry for the Admin Console.
#[derive(Clone, Default)]
pub struct Telemetry(Arc<Mutex<TelemetrySnapshot>>);

impl Telemetry {
    fn configured(bind_addr: SocketAddr, identity: String) -> Self {
        Self(Arc::new(Mutex::new(TelemetrySnapshot {
            configured: true,
            bind_addr: Some(bind_addr.to_string()),
            identity: Some(identity),
            accepted_count: 0,
            denied_count: 0,
            malformed_count: 0,
            last_accepted_at_ms: None,
        })))
    }

    pub fn snapshot(&self) -> TelemetrySnapshot {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn record_accepted(&self) {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.accepted_count = guard.accepted_count.saturating_add(1);
        guard.last_accepted_at_ms = Some(crate::shared_point::now_ms());
    }

    fn record_denied(&self) {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.denied_count = guard.denied_count.saturating_add(1);
    }

    fn record_malformed(&self) {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.malformed_count = guard.malformed_count.saturating_add(1);
    }
}

/// Bound loopback-only UDP CoT ingest listener paired with a device identity.
pub struct UdpIngest {
    socket: UdpSocket,
    identity: String,
    telemetry: Telemetry,
}

impl UdpIngest {
    /// Validate invariants and bind the loopback UDP socket.
    ///
    /// Rejects non-loopback IP addresses and malformed SHA-256 identities so an
    /// unauthenticated network UDP listener can never be opened accidentally.
    pub fn bind(address: SocketAddr, identity: String) -> io::Result<Self> {
        if !address.ip().is_loopback() {
            return Err(invalid(
                "--udp-ingest must be an explicit loopback IP address and port",
            ));
        }
        if !device::valid_id(&identity) {
            return Err(invalid(
                "invalid --udp-ingest-identity; expected 64 lowercase hexadecimal characters",
            ));
        }
        let socket = UdpSocket::bind(address)
            .map_err(|e| invalid(format!("bind UDP ingest {address}: {e}")))?;
        socket.set_read_timeout(Some(READ_TIMEOUT))?;
        let local_addr = socket.local_addr()?;
        let telemetry = Telemetry::configured(local_addr, identity.clone());
        Ok(Self {
            socket,
            identity,
            telemetry,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// Shareable handle to live UDP ingest counters and configuration.
    pub fn telemetry(&self) -> Telemetry {
        self.telemetry.clone()
    }

    /// Receive bounded datagrams until `stop` is signaled, enforcing per-datagram
    /// fail-closed authorization and strict single-event CoT XML validation.
    pub(crate) fn run(
        self,
        channel: Channel,
        policy: device::Store,
        stop: Arc<AtomicBool>,
        monitor: Monitor,
        on_event: impl Fn(&str, &[u8]),
    ) {
        crate::audit::record("udp_ingest", "started", Some(&self.identity), None);
        let mut buf = vec![0u8; MAX_DATAGRAM_BYTES + 1];
        while !stop.load(Ordering::Acquire) {
            let size = match self.socket.recv(&mut buf) {
                Ok(size) => size,
                Err(err)
                    if matches!(
                        err.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
            };
            match policy.can_send_any_channel(&self.identity) {
                Ok(true) => (),
                Ok(false) | Err(_) => {
                    self.telemetry.record_denied();
                    monitor.update(|s| s.authorization_rejected += 1);
                    crate::audit::record("udp_ingest", "denied", Some(&self.identity), None);
                    continue;
                }
            }
            let frame = match parse_datagram(&buf[..size]) {
                Ok(frame) => frame,
                Err(_) => {
                    self.telemetry.record_malformed();
                    crate::audit::record("udp_ingest", "malformed", Some(&self.identity), None);
                    continue;
                }
            };
            let event = Arc::new(frame);
            match channel.relay_from_identity(&self.identity, &policy, event.clone()) {
                Ok(true) => {
                    self.telemetry.record_accepted();
                    on_event(&self.identity, &event);
                    // Emit accepted ingests to stderr only so high-rate sensor
                    // traffic does not evict admin, security, or lifecycle
                    // events from the 500-entry in-memory audit ring buffer.
                    crate::audit::record_stderr_only(
                        "udp_ingest",
                        "accepted",
                        Some(&self.identity),
                        None,
                    );
                }
                Ok(false) => (),
                Err(_) => {
                    self.telemetry.record_denied();
                    monitor.update(|s| s.authorization_rejected += 1);
                    crate::audit::record("udp_ingest", "denied", Some(&self.identity), None);
                }
            }
        }
        crate::audit::record("udp_ingest", "stopped", Some(&self.identity), None);
    }
}

/// Validate a single bounded UTF-8 CoT XML `<event ...>...</event>` datagram,
/// returning the exact original event bytes (preserving unknown `<detail>` elements).
pub fn parse_datagram(payload: &[u8]) -> io::Result<Vec<u8>> {
    if payload.is_empty() || payload.len() > MAX_DATAGRAM_BYTES {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "UDP CoT datagram is empty or exceeds 64 KiB limit",
        ));
    }
    if std::str::from_utf8(payload).is_err() {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "UDP CoT datagram must be valid UTF-8",
        ));
    }
    let mut reader = CotReader::with_limit(Cursor::new(payload), MAX_DATAGRAM_BYTES);
    let Some(frame) = reader.next() else {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "UDP CoT datagram contains no event",
        ));
    };
    let frame = frame?;
    if reader.next().is_some() {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "UDP CoT datagram must contain exactly one event",
        ));
    }
    let xml = std::str::from_utf8(&frame)
        .map_err(|_| io::Error::new(ErrorKind::InvalidData, "UDP CoT event is not valid UTF-8"))?;
    let document = roxmltree::Document::parse(xml)
        .map_err(|e| io::Error::new(ErrorKind::InvalidData, format!("invalid CoT XML: {e}")))?;
    if !document.root_element().has_tag_name("event") {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "expected event root",
        ));
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn bind_rejects_non_loopback_and_invalid_identity() {
        for addr in [
            "0.0.0.0:8087",
            "192.168.1.50:8087",
            "[::]:8087",
            "[::ffff:127.0.0.1]:8087",
        ] {
            let err = UdpIngest::bind(addr.parse().unwrap(), VALID_ID.into())
                .err()
                .expect("non-loopback address should fail");
            assert_eq!(err.kind(), ErrorKind::InvalidInput, "{addr}");
        }
        for bad_id in [
            "",
            "abc",
            "0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde",
        ] {
            let err = UdpIngest::bind("127.0.0.1:0".parse().unwrap(), bad_id.into())
                .err()
                .expect("invalid identity should fail");
            assert_eq!(err.kind(), ErrorKind::InvalidInput, "{bad_id}");
        }
        let bound = UdpIngest::bind("127.0.0.1:0".parse().unwrap(), VALID_ID.into()).unwrap();
        assert!(bound.local_addr().unwrap().ip().is_loopback());
        assert_eq!(bound.identity(), VALID_ID);
    }

    #[test]
    fn parse_datagram_preserves_unknown_detail_and_allows_surrounding_whitespace() {
        let xml = concat!(
            r#"<event version="2.0" uid="sensor-1" type="a-f-G-U-C" how="m-g" "#,
            r#"time="2026-12-18T20:00:00.000Z" start="2026-12-18T20:00:00.000Z" "#,
            r#"stale="2026-12-18T20:05:00.000Z">"#,
            r#"<point lat="35.0" lon="-110.0" hae="0" ce="10" le="10"/>"#,
            r#"<detail><contact callsign="ADS-B"/><adsb icao="a1b2c3" alt="35000"/></detail>"#,
            r#"</event>"#
        );
        let padded = format!("  {xml}\r\n");
        let parsed = parse_datagram(padded.as_bytes()).unwrap();
        assert_eq!(parsed, xml.as_bytes());

        let with_decl = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{xml}");
        let parsed_decl = parse_datagram(with_decl.as_bytes()).unwrap();
        assert_eq!(parsed_decl, with_decl.as_bytes());
    }

    #[test]
    fn parse_datagram_enforces_64k_bound_and_rejects_malformed_inputs() {
        let prefix = b"<event uid=\"sized\"><detail>";
        let suffix = b"</detail></event>";
        let mut exact = prefix.to_vec();
        exact.resize(MAX_DATAGRAM_BYTES - suffix.len(), b'x');
        exact.extend_from_slice(suffix);
        assert_eq!(exact.len(), MAX_DATAGRAM_BYTES);
        assert_eq!(parse_datagram(&exact).unwrap(), exact);

        let mut oversized = prefix.to_vec();
        oversized.resize(MAX_DATAGRAM_BYTES + 1 - suffix.len(), b'x');
        oversized.extend_from_slice(suffix);
        assert!(parse_datagram(&oversized).is_err());

        for bad in [
            b"".as_slice(),
            b"   \r\n\t",
            b"\xff\xfe<event/>",
            b"not xml at all",
            b"<other uid=\"1\"/>",
            b"<event uid=\"1\"><detail>",
            b"<event uid=\"1\"><detail></event>",
            b"<!DOCTYPE event><event uid=\"1\"/>",
            b"<event uid=\"1\"/><event uid=\"2\"/>",
            b"<event uid=\"1\"/>trailing",
            b"<event uid=\"1\" uid=\"2\"/>",
        ] {
            assert!(
                parse_datagram(bad).is_err(),
                "expected rejection for {:?}",
                String::from_utf8_lossy(bad)
            );
        }
    }
}
