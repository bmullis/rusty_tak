//! Minimal allowlisted local audit output. Never pass payloads or raw errors here.
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

/// Maximum number of sanitized `audit_v1` events retained in the in-memory ring buffer.
pub const MAX_RING_ENTRIES: usize = 500;

/// One sanitized `audit_v1` record stored in the bounded in-memory ring buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub event: &'static str,
    pub outcome: &'static str,
    pub actor: &'static str,
    pub identity: String,
    pub session: String,
}

/// Optional exact-match filters and result cap for querying the audit ring buffer.
#[derive(Clone, Copy, Debug)]
pub struct Filter<'a> {
    pub event: Option<&'a str>,
    pub outcome: Option<&'a str>,
    pub actor: Option<&'a str>,
    pub limit: usize,
}

/// Snapshot returned from the bounded in-memory audit ring buffer.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub entries: Vec<Entry>,
    pub total_buffered: usize,
    pub capacity: usize,
}

struct Ring {
    next_seq: u64,
    entries: VecDeque<Entry>,
}

fn ring() -> &'static Mutex<Ring> {
    static RING: OnceLock<Mutex<Ring>> = OnceLock::new();
    RING.get_or_init(|| {
        Mutex::new(Ring {
            next_seq: 1,
            entries: VecDeque::with_capacity(MAX_RING_ENTRIES),
        })
    })
}

fn timestamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

/// Record the effective startup configuration without paths or key material.
/// The reference changes with the server chain, trust bundle, bind address or
/// authorization mode. Restarting is the only supported configuration update.
pub fn configuration(reference: &[u8]) {
    record(
        "configuration",
        "applied",
        Some(&crate::device::identity(reference)),
        None,
    );
}

fn emit(
    event: &'static str,
    outcome: &'static str,
    identity: Option<&str>,
    session: Option<&str>,
    buffer: bool,
) {
    // A closed collector must not panic a session thread. Retention and delivery
    // guarantees belong to the operator's stderr collector.
    let shared_resource = matches!(event, "shared_point" | "shared_map_object");
    let ts = timestamp();
    let actor = if event == "access"
        || event == "udp_ingest"
        || event == "geofence_breach"
        || (event == "mbtiles_store" && session.is_none())
        || (matches!(
            event,
            "history_store" | "video_store" | "emergency_store" | "geofence_store"
        ) && outcome == "unavailable"
            && session.is_none())
        || ((shared_resource || event == "emergency") && outcome == "expired")
    {
        "server"
    } else if session.is_some()
        || event == "enrollment"
        || event == "video_vcm"
        || event == "emergency"
        || event == "browser_chat"
        || event == "sse_stream"
        || event == "geofence_rule"
        || event == "geofence_ack"
        || shared_resource
        || event.starts_with("operator_")
    {
        "peer"
    } else {
        "local_cli"
    };
    let identity_str = identity.unwrap_or("unknown");
    let session_str = session.unwrap_or("none");
    let _ = writeln!(
        io::stderr().lock(),
        "audit_v1 timestamp_ms={ts} event={event} outcome={outcome} actor={actor} identity={identity_str} session={session_str}"
    );
    if buffer {
        let mut guard = ring().lock().unwrap_or_else(|e| e.into_inner());
        let seq = guard.next_seq;
        guard.next_seq = guard.next_seq.saturating_add(1);
        if guard.entries.len() >= MAX_RING_ENTRIES {
            guard.entries.pop_front();
        }
        guard.entries.push_back(Entry {
            seq,
            timestamp_ms: u64::try_from(ts).unwrap_or(u64::MAX),
            event,
            outcome,
            actor,
            identity: identity_str.to_owned(),
            session: session_str.to_owned(),
        });
    }
}

/// Values must be static classifications or generated hexadecimal references.
pub(crate) fn record(
    event: &'static str,
    outcome: &'static str,
    identity: Option<&str>,
    session: Option<&str>,
) {
    emit(event, outcome, identity, session, true);
}

/// Emit an `audit_v1` line to stderr without appending to the in-memory ring buffer.
/// Used by allowed Admin Console GET reads (`operator_read`, `operator_audit_read`)
/// so periodic dashboard refreshes keep full stderr attribution without evicting
/// mutations, denials, and session/lifecycle events from the 500-entry ring buffer.
pub(crate) fn record_stderr_only(
    event: &'static str,
    outcome: &'static str,
    identity: Option<&str>,
    session: Option<&str>,
) {
    emit(event, outcome, identity, session, false);
}

/// Return recent sanitized `audit_v1` entries from the bounded in-memory buffer,
/// ordered newest first, after applying optional exact-match filters.
pub fn recent(filter: Filter<'_>) -> Snapshot {
    let guard = ring().lock().unwrap_or_else(|e| e.into_inner());
    let total_buffered = guard.entries.len();
    let entries = guard
        .entries
        .iter()
        .rev()
        .filter(|entry| {
            filter.event.is_none_or(|e| entry.event == e)
                && filter.outcome.is_none_or(|o| entry.outcome == o)
                && filter.actor.is_none_or(|a| entry.actor == a)
        })
        .take(filter.limit)
        .cloned()
        .collect();
    Snapshot {
        entries,
        total_buffered,
        capacity: MAX_RING_ENTRIES,
    }
}

pub(crate) struct Session {
    id: String,
    identity: Option<String>,
    opened: bool,
}

impl Session {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let session = Self {
            id: format!(
                "{:x}-{:x}-{:x}",
                std::process::id(),
                timestamp(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ),
            identity: None,
            opened: false,
        };
        session.record("connection", "accepted");
        session
    }
    pub fn authenticated(&mut self, der: &[u8]) {
        self.identity = Some(crate::device::identity(der));
        self.record("authentication", "success");
    }
    pub fn record(&self, event: &'static str, outcome: &'static str) {
        record(event, outcome, self.identity.as_deref(), Some(&self.id));
    }
    pub fn open(&mut self) {
        self.opened = true;
        self.record("session", "opened");
    }
    pub(crate) fn session_id(&self) -> &str {
        &self.id
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.record(
            "session",
            if self.opened {
                "closed"
            } else {
                "not_admitted"
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_is_bounded_and_unbuffered_reads_do_not_append() {
        for _ in 0..(MAX_RING_ENTRIES + 25) {
            record("unit_ring_bound", "allowed", None, None);
        }
        let snap = recent(Filter {
            event: None,
            outcome: None,
            actor: None,
            limit: 10,
        });
        assert_eq!(snap.capacity, MAX_RING_ENTRIES);
        assert_eq!(snap.total_buffered, MAX_RING_ENTRIES);
        assert_eq!(snap.entries.len(), 10);
        assert!(snap.entries[0].seq > snap.entries[9].seq);

        record_stderr_only("unit_unbuffered_read", "allowed", None, None);
        let unbuffered = recent(Filter {
            event: Some("unit_unbuffered_read"),
            outcome: None,
            actor: None,
            limit: 10,
        });
        assert!(unbuffered.entries.is_empty());

        record("browser_chat", "sent", Some("abc123"), None);
        let chat_audit = recent(Filter {
            event: Some("browser_chat"),
            outcome: Some("sent"),
            actor: Some("peer"),
            limit: 5,
        });
        assert!(!chat_audit.entries.is_empty());
        assert_eq!(chat_audit.entries[0].actor, "peer");
        assert_eq!(chat_audit.entries[0].identity, "abc123");

        record("sse_stream", "connected", Some("def456"), Some("sse-1-1"));
        record("sse_stream", "unauthenticated", None, None);
        let sse_audit = recent(Filter {
            event: Some("sse_stream"),
            outcome: None,
            actor: Some("peer"),
            limit: 5,
        });
        assert!(sse_audit.entries.len() >= 2);
        assert_eq!(sse_audit.entries[0].actor, "peer");
        assert_eq!(sse_audit.entries[0].outcome, "unauthenticated");
        assert_eq!(sse_audit.entries[1].actor, "peer");
        assert_eq!(sse_audit.entries[1].outcome, "connected");
        assert_eq!(sse_audit.entries[1].identity, "def456");

        record("geofence_rule", "created", Some("peer01"), None);
        record("geofence_ack", "acknowledged", Some("peer01"), None);
        record("geofence_breach", "enter", Some("sender01"), Some("sess-1"));
        record("geofence_store", "unavailable", None, None);
        let rule_audit = recent(Filter {
            event: Some("geofence_rule"),
            outcome: Some("created"),
            actor: Some("peer"),
            limit: 2,
        });
        assert_eq!(rule_audit.entries[0].actor, "peer");
        let ack_audit = recent(Filter {
            event: Some("geofence_ack"),
            outcome: Some("acknowledged"),
            actor: Some("peer"),
            limit: 2,
        });
        assert_eq!(ack_audit.entries[0].actor, "peer");
        let breach_audit = recent(Filter {
            event: Some("geofence_breach"),
            outcome: Some("enter"),
            actor: Some("server"),
            limit: 2,
        });
        assert_eq!(breach_audit.entries[0].actor, "server");
        let store_audit = recent(Filter {
            event: Some("geofence_store"),
            outcome: Some("unavailable"),
            actor: Some("server"),
            limit: 2,
        });
        assert_eq!(store_audit.entries[0].actor, "server");
    }
}
