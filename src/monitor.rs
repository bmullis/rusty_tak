//! Aggregate process-local monitoring, deliberately without peer or event data.
use std::{
    io::Write,
    sync::{Arc, Mutex},
};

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
