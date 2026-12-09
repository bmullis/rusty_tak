//! Bounded listener lifecycle, independent of credential loading.
use crate::relay::Channel;
use rustls::ServerConfig;
use std::{
    io,
    net::{Shutdown, TcpListener},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct Limits {
    /// Advertise and negotiate TAK version 1; false preserves legacy XML streams.
    pub tak_v1: bool,
    pub connections: usize,
    pub handshake_timeout: Duration,
    /// Includes time waiting for the first byte; resets only after a whole event.
    pub frame_timeout: Duration,
    pub frame_bytes: usize,
    pub recipient_queue: usize,
    pub write_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            tak_v1: false,
            connections: 64,
            handshake_timeout: Duration::from_secs(10),
            frame_timeout: Duration::from_secs(10),
            frame_bytes: crate::MAX_EVENT_BYTES,
            recipient_queue: 16,
            write_timeout: Duration::from_secs(10),
        }
    }
}

impl Limits {
    pub fn validate(&self) -> io::Result<()> {
        if self.connections == 0
            || self.frame_bytes == 0
            || self.recipient_queue == 0
            || self.handshake_timeout.is_zero()
            || self.frame_timeout.is_zero()
            || self.write_timeout.is_zero()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "session limits must be nonzero",
            ));
        }
        Ok(())
    }
}

/// Stops accepting, closes every socket (including handshakes), and joins all
/// session workers before returning. Excess connections are closed before spawn.
pub fn serve(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    policy: Option<crate::device::Store>,
    limits: Limits,
    stop: Arc<AtomicBool>,
    on_event: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
) -> io::Result<()> {
    serve_with_monitor(
        listener,
        config,
        policy,
        limits,
        stop,
        crate::monitor::Monitor::default(),
        on_event,
    )
}

/// Like `serve`, exposing aggregate snapshots through a fresh monitor handle.
/// Emits local stderr snapshots at startup, once per second and during shutdown.
pub fn serve_with_monitor(
    listener: TcpListener,
    config: Arc<ServerConfig>,
    policy: Option<crate::device::Store>,
    limits: Limits,
    stop: Arc<AtomicBool>,
    monitor: crate::monitor::Monitor,
    on_event: impl Fn(&[u8], &[u8]) + Send + Sync + 'static,
) -> io::Result<()> {
    limits.validate()?;
    listener.set_nonblocking(true)?;
    let channel = Channel::monitored(monitor.clone());
    let on_event = Arc::new(on_event);
    let mut sessions: Vec<(std::net::TcpStream, thread::JoinHandle<()>)> = Vec::new();
    monitor.update(|s| {
        s.ready = !stop.load(Ordering::Acquire);
        s.connection_limit = limits.connections;
    });
    monitor.emit();
    let mut last_report = Instant::now();
    let result = loop {
        if last_report.elapsed() >= Duration::from_secs(1) {
            monitor.emit();
            last_report = Instant::now();
        }
        let mut index = 0;
        while index < sessions.len() {
            if sessions[index].1.is_finished() {
                let (_, worker) = sessions.swap_remove(index);
                let _ = worker.join();
            } else {
                index += 1;
            }
        }
        if stop.load(Ordering::Acquire) {
            break Ok(());
        }
        match listener.accept() {
            Ok((socket, _)) => {
                if let Err(error) = socket.set_nonblocking(false) {
                    break Err(error);
                }
                if sessions.len() >= limits.connections {
                    monitor.update(|s| s.capacity_rejected += 1);
                    let _ = socket.shutdown(Shutdown::Both);
                    continue;
                }
                let control = match socket.try_clone() {
                    Ok(control) => control,
                    Err(error) => break Err(error),
                };
                let channel = channel.clone();
                let config = config.clone();
                let policy = policy.clone();
                let limits = limits.clone();
                let on_event = on_event.clone();
                let connection = monitor.connection();
                let worker = thread::spawn(move || {
                    let _connection = connection;
                    if channel
                        .receive_with_limits(
                            socket,
                            config,
                            policy.as_ref(),
                            &limits,
                            |id, event| on_event(id, event),
                        )
                        .is_err()
                    {
                        eprintln!("Session closed: protocol, transport or authorization failure");
                    }
                });
                sessions.push((control, worker));
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
            Err(error) => break Err(error),
        }
    };
    monitor.update(|s| s.ready = false);
    monitor.emit();
    drop(listener);
    for (socket, _) in &sessions {
        let _ = socket.shutdown(Shutdown::Both);
    }
    for (_, worker) in sessions {
        let _ = worker.join();
    }
    monitor.emit();
    result
}
