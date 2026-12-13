//! Minimal allowlisted local audit output. Never pass payloads or raw errors here.
use std::{
    io::{self, Write},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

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

/// Values must be static classifications or generated hexadecimal references.
pub(crate) fn record(
    event: &'static str,
    outcome: &'static str,
    identity: Option<&str>,
    session: Option<&str>,
) {
    // A closed collector must not panic a session thread. Retention and delivery
    // guarantees belong to the operator's stderr collector.
    let shared_resource = matches!(event, "shared_point" | "shared_map_object");
    let _ = writeln!(
        io::stderr().lock(),
        "audit_v1 timestamp_ms={} event={} outcome={} actor={} identity={} session={}",
        timestamp(),
        event,
        outcome,
        if event == "access" || (shared_resource && outcome == "expired") {
            "server"
        } else if session.is_some()
            || event == "enrollment"
            || shared_resource
            || event.starts_with("operator_")
        {
            "peer"
        } else {
            "local_cli"
        },
        identity.unwrap_or("unknown"),
        session.unwrap_or("none")
    );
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
