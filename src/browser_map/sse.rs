//! Server-Sent Events (`GET /map/api/events`) streaming hub.
//!
//! Isolates `ChangeNotifier` wakeups, bounded [`MAX_SSE_CLIENTS`] RAII slot
//! accounting, keepalive ticks, periodic directory lease refreshes, immediate
//! post-revocation teardown, clean `SIGTERM` drain, and sanitized `audit_v1`
//! `sse_stream` records behind a small interface (`notify_change`, `shutdown`,
//! `active_clients`, `handle_stream`).
use super::gate::{AccessAudit, CsrfAudit, MapHttpGate, RoutePolicy, error_response};
use crate::{
    device::Store,
    https::{HandlerOutput, Request, Response, StreamResponse, StreamWriter},
};
use std::{
    io,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// Maximum number of concurrent authenticated SSE streams (`GET /map/api/events`).
/// Bounded separately from the 64-connection HTTPS pool so SSE streams cannot
/// starve tiles or REST API requests.
pub const MAX_SSE_CLIENTS: usize = 16;

const SSE_KEEPALIVE: &[u8] = b": keepalive\n\n";
const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const SSE_WAIT_TICK: Duration = Duration::from_millis(250);
const SSE_RESYNC_INTERVAL: Duration = Duration::from_millis(500);
const SSE_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

const SSE_POLICY: RoutePolicy = RoutePolicy {
    allowed_methods: &["GET"],
    require_admin: false,
    html_error_body: false,
    access_audit: AccessAudit::SseStream,
    csrf_audit: CsrfAudit::None,
};

/// Channel-filtered JSON snapshots delivered on an authenticated SSE stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerSnapshots {
    pub tracks: String,
    pub chat: String,
    pub geofences: Option<String>,
}

#[derive(Default)]
struct ChangeNotifier {
    revision: Mutex<u64>,
    condvar: Condvar,
}

impl ChangeNotifier {
    fn notify(&self) {
        let mut rev = self.revision.lock().unwrap_or_else(|e| e.into_inner());
        *rev = rev.wrapping_add(1);
        self.condvar.notify_all();
    }

    fn revision(&self) -> u64 {
        *self.revision.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait_for_change(&self, last_revision: u64, stop: &AtomicBool, timeout: Duration) -> u64 {
        let guard = self.revision.lock().unwrap_or_else(|e| e.into_inner());
        if *guard != last_revision || stop.load(Ordering::Acquire) {
            return *guard;
        }
        let (guard, _) = self
            .condvar
            .wait_timeout(guard, timeout)
            .unwrap_or_else(|e| e.into_inner());
        *guard
    }
}

struct SseClientGuard(Arc<AtomicUsize>);

impl Drop for SseClientGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn next_sse_session_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("sse-{:x}-{:x}", std::process::id(), seq)
}

fn format_sse_frame(event: &str, json_payload: &str) -> Vec<u8> {
    debug_assert!(!json_payload.contains(['\r', '\n']));
    format!("event: {event}\ndata: {json_payload}\n\n").into_bytes()
}

/// Internal write seam allowing the SSE loop to run against both real TLS
/// [`StreamWriter`]s and in-memory test sinks.
trait SseSink {
    fn write_chunk(&mut self, bytes: &[u8], timeout: Duration) -> io::Result<()>;
    fn is_peer_closed(&mut self) -> bool;
}

impl SseSink for StreamWriter<'_> {
    fn write_chunk(&mut self, bytes: &[u8], timeout: Duration) -> io::Result<()> {
        StreamWriter::write_chunk(self, bytes, timeout)
    }

    fn is_peer_closed(&mut self) -> bool {
        StreamWriter::is_peer_closed(self)
    }
}

#[derive(Clone, Copy)]
struct StreamTimings {
    wait_tick: Duration,
    resync_interval: Duration,
    keepalive_interval: Duration,
    write_timeout: Duration,
}

impl Default for StreamTimings {
    fn default() -> Self {
        Self {
            wait_tick: SSE_WAIT_TICK,
            resync_interval: SSE_RESYNC_INTERVAL,
            keepalive_interval: SSE_KEEPALIVE_INTERVAL,
            write_timeout: SSE_WRITE_TIMEOUT,
        }
    }
}

/// Streaming hub managing active browser-map SSE connections, change wakeups,
/// and graceful shutdown.
#[derive(Clone)]
pub struct SseHub {
    notifier: Arc<ChangeNotifier>,
    stop: Arc<AtomicBool>,
    clients: Arc<AtomicUsize>,
}

impl Default for SseHub {
    fn default() -> Self {
        Self::new(Arc::new(AtomicBool::new(false)))
    }
}

impl SseHub {
    /// Construct a hub bound to the server's shared shutdown flag.
    pub fn new(stop: Arc<AtomicBool>) -> Self {
        Self {
            notifier: Arc::new(ChangeNotifier::default()),
            stop,
            clients: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Replace the shared shutdown flag before streams are accepted.
    pub fn set_stop(&mut self, stop: Arc<AtomicBool>) {
        self.stop = stop;
    }

    /// Wake all active SSE streams so they recompute and push changed snapshots.
    pub fn notify_change(&self) {
        self.notifier.notify();
    }

    /// Signal shutdown and immediately wake every active SSE stream so it sends
    /// TLS `close_notify` and records its `disconnected` audit event cleanly.
    pub fn shutdown(&self) {
        let mut rev = self
            .notifier
            .revision
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.stop.store(true, Ordering::Release);
        *rev = rev.wrapping_add(1);
        self.notifier.condvar.notify_all();
    }

    /// Shareable counter of currently active authenticated SSE client streams.
    pub fn active_clients(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.clients)
    }

    /// Authenticate and open a bounded, revocation-aware SSE stream for `GET /map/api/events`.
    pub fn handle_stream<F>(
        &self,
        devices: Store,
        gate: &MapHttpGate,
        request: Request,
        snapshots: F,
    ) -> HandlerOutput
    where
        F: Fn(&str) -> Result<ViewerSnapshots, u16> + Send + Sync + 'static,
    {
        if request.method != "GET" {
            return HandlerOutput::Buffered(gate.apply_headers(Response::empty(405)));
        }
        if self.stop.load(Ordering::Acquire) {
            return HandlerOutput::Buffered(gate.apply_headers(Response::empty(503)));
        }
        let recipient = match gate.authenticate(&devices, &request, SSE_POLICY) {
            Ok(ctx) => ctx.actor().to_owned(),
            Err(response) => return HandlerOutput::Buffered(response),
        };
        if self
            .clients
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < MAX_SSE_CLIENTS).then_some(n + 1)
            })
            .is_err()
        {
            crate::audit::record("sse_stream", "capacity_rejected", Some(&recipient), None);
            return HandlerOutput::Buffered(
                gate.apply_headers(error_response(503, "Too many active event streams.")),
            );
        }
        let guard = SseClientGuard(Arc::clone(&self.clients));
        let directory_refresh_interval = match devices.directory_config() {
            Some(config) => match crate::directory::has_lease(&devices, &recipient) {
                Ok(true) => match crate::directory::refresh_interval(config) {
                    Ok(interval) => interval,
                    Err(_) => {
                        crate::audit::record("sse_stream", "unavailable", Some(&recipient), None);
                        return HandlerOutput::Buffered(gate.apply_headers(Response::empty(503)));
                    }
                },
                Ok(false) => None,
                Err(_) => {
                    crate::audit::record("sse_stream", "unavailable", Some(&recipient), None);
                    return HandlerOutput::Buffered(gate.apply_headers(Response::empty(503)));
                }
            },
            None => None,
        };
        let initial_dir_refresh = match directory_refresh_interval {
            Some(interval) => match Instant::now().checked_add(interval) {
                Some(deadline) => Some(deadline),
                None => {
                    crate::audit::record("sse_stream", "unavailable", Some(&recipient), None);
                    return HandlerOutput::Buffered(gate.apply_headers(Response::empty(503)));
                }
            },
            None => None,
        };
        let initial_rev = self.notifier.revision();
        let initial_snapshots = match snapshots(&recipient) {
            Ok(val) => val,
            Err(status) => {
                crate::audit::record("sse_stream", "unavailable", Some(&recipient), None);
                return HandlerOutput::Buffered(gate.apply_headers(Response::empty(status)));
            }
        };
        let sse_session_id = next_sse_session_id();
        let hub = self.clone();
        let headers = gate.stream_headers();
        HandlerOutput::Stream(StreamResponse {
            status: 200,
            content_type: "text/event-stream",
            headers,
            run: Box::new(move |writer: &mut StreamWriter<'_>| {
                hub.run_loop(
                    writer,
                    guard,
                    &devices,
                    &recipient,
                    &sse_session_id,
                    directory_refresh_interval,
                    initial_dir_refresh,
                    initial_rev,
                    initial_snapshots,
                    &snapshots,
                    StreamTimings::default(),
                );
            }),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn run_loop<S, F>(
        &self,
        writer: &mut S,
        guard: SseClientGuard,
        devices: &Store,
        recipient: &str,
        sse_session_id: &str,
        directory_refresh_interval: Option<Duration>,
        initial_dir_refresh: Option<Instant>,
        initial_rev: u64,
        initial_snapshots: ViewerSnapshots,
        snapshots: &F,
        timings: StreamTimings,
    ) where
        S: SseSink + ?Sized,
        F: Fn(&str) -> Result<ViewerSnapshots, u16>,
    {
        let _guard = guard;
        crate::audit::record(
            "sse_stream",
            "connected",
            Some(recipient),
            Some(sse_session_id),
        );
        if self.stop.load(Ordering::Acquire) {
            crate::audit::record(
                "sse_stream",
                "disconnected",
                Some(recipient),
                Some(sse_session_id),
            );
            return;
        }
        if let Err(err) = devices.authorize(recipient) {
            record_auth_error(err, recipient, sse_session_id);
            return;
        }
        let initial_snapshot_frame = format_sse_frame("snapshot", &initial_snapshots.tracks);
        let initial_chat_frame = format_sse_frame("chat", &initial_snapshots.chat);
        if writer
            .write_chunk(&initial_snapshot_frame, timings.write_timeout)
            .is_err()
            || writer
                .write_chunk(&initial_chat_frame, timings.write_timeout)
                .is_err()
        {
            crate::audit::record(
                "sse_stream",
                "disconnected",
                Some(recipient),
                Some(sse_session_id),
            );
            return;
        }
        if let Some(ref geo_payload) = initial_snapshots.geofences {
            let initial_geo_frame = format_sse_frame("geofences", geo_payload);
            if writer
                .write_chunk(&initial_geo_frame, timings.write_timeout)
                .is_err()
            {
                crate::audit::record(
                    "sse_stream",
                    "disconnected",
                    Some(recipient),
                    Some(sse_session_id),
                );
                return;
            }
        }
        let mut last_tracks = initial_snapshots.tracks;
        let mut last_chat = initial_snapshots.chat;
        let mut last_geofences = initial_snapshots.geofences;
        let mut last_rev = initial_rev;
        let mut last_write = Instant::now();
        let mut last_resync = Instant::now();
        let mut next_dir_refresh = initial_dir_refresh;

        loop {
            let current_rev =
                self.notifier
                    .wait_for_change(last_rev, &self.stop, timings.wait_tick);
            let notified = current_rev != last_rev;
            last_rev = current_rev;

            if self.stop.load(Ordering::Acquire) || writer.is_peer_closed() {
                crate::audit::record(
                    "sse_stream",
                    "disconnected",
                    Some(recipient),
                    Some(sse_session_id),
                );
                break;
            }

            if let Err(err) = devices.authorize(recipient) {
                record_auth_error(err, recipient, sse_session_id);
                break;
            }

            if let (Some(interval), Some(deadline)) = (directory_refresh_interval, next_dir_refresh)
                && Instant::now() >= deadline
            {
                if let Err(err) = devices.admit(recipient) {
                    record_auth_error(err, recipient, sse_session_id);
                    break;
                }
                match Instant::now().checked_add(interval) {
                    Some(next) => next_dir_refresh = Some(next),
                    None => {
                        crate::audit::record(
                            "sse_stream",
                            "revoked",
                            Some(recipient),
                            Some(sse_session_id),
                        );
                        break;
                    }
                }
            }

            if notified || last_resync.elapsed() >= timings.resync_interval {
                last_resync = Instant::now();
                let Ok(next) = snapshots(recipient) else {
                    crate::audit::record(
                        "sse_stream",
                        "unavailable",
                        Some(recipient),
                        Some(sse_session_id),
                    );
                    break;
                };

                if next.tracks != last_tracks {
                    if let Err(err) = devices.authorize(recipient) {
                        record_auth_error(err, recipient, sse_session_id);
                        break;
                    }
                    let frame = format_sse_frame("snapshot", &next.tracks);
                    if writer.write_chunk(&frame, timings.write_timeout).is_err() {
                        crate::audit::record(
                            "sse_stream",
                            "disconnected",
                            Some(recipient),
                            Some(sse_session_id),
                        );
                        break;
                    }
                    last_tracks = next.tracks;
                    last_write = Instant::now();
                }

                if next.chat != last_chat {
                    if let Err(err) = devices.authorize(recipient) {
                        record_auth_error(err, recipient, sse_session_id);
                        break;
                    }
                    let frame = format_sse_frame("chat", &next.chat);
                    if writer.write_chunk(&frame, timings.write_timeout).is_err() {
                        crate::audit::record(
                            "sse_stream",
                            "disconnected",
                            Some(recipient),
                            Some(sse_session_id),
                        );
                        break;
                    }
                    last_chat = next.chat;
                    last_write = Instant::now();
                }

                if next.geofences != last_geofences {
                    if let Err(err) = devices.authorize(recipient) {
                        record_auth_error(err, recipient, sse_session_id);
                        break;
                    }
                    if let Some(ref geo_payload) = next.geofences {
                        let frame = format_sse_frame("geofences", geo_payload);
                        if writer.write_chunk(&frame, timings.write_timeout).is_err() {
                            crate::audit::record(
                                "sse_stream",
                                "disconnected",
                                Some(recipient),
                                Some(sse_session_id),
                            );
                            break;
                        }
                        last_write = Instant::now();
                    }
                    last_geofences = next.geofences;
                }
            }

            if last_write.elapsed() >= timings.keepalive_interval {
                if let Err(err) = devices.authorize(recipient) {
                    record_auth_error(err, recipient, sse_session_id);
                    break;
                }
                if writer
                    .write_chunk(SSE_KEEPALIVE, timings.write_timeout)
                    .is_err()
                {
                    crate::audit::record(
                        "sse_stream",
                        "disconnected",
                        Some(recipient),
                        Some(sse_session_id),
                    );
                    break;
                }
                last_write = Instant::now();
            }
        }
    }
}

fn record_auth_error(err: io::Error, recipient: &str, sse_session_id: &str) {
    let outcome = if err.kind() == io::ErrorKind::PermissionDenied {
        "revoked"
    } else {
        "unavailable"
    };
    crate::audit::record("sse_stream", outcome, Some(recipient), Some(sse_session_id));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::identity;

    #[derive(Clone, Default)]
    struct FakeSink {
        frames: Arc<Mutex<Vec<String>>>,
        closed: Arc<AtomicBool>,
    }

    impl FakeSink {
        fn frames_snapshot(&self) -> Vec<String> {
            self.frames.lock().unwrap().clone()
        }
    }

    impl SseSink for FakeSink {
        fn write_chunk(&mut self, bytes: &[u8], _timeout: Duration) -> io::Result<()> {
            if self.closed.load(Ordering::Acquire) {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"));
            }
            self.frames
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(bytes).into_owned());
            Ok(())
        }

        fn is_peer_closed(&mut self) -> bool {
            self.closed.load(Ordering::Acquire)
        }
    }

    fn setup_store() -> (tempfile::TempDir, Store, Vec<u8>, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(&dir.path().join("devices.sqlite")).unwrap();
        let leaf = b"sse-test-viewer-leaf".to_vec();
        let id = identity(&leaf);
        store
            .connect(true)
            .unwrap()
            .execute("INSERT INTO devices(id, enabled) VALUES (?1, 1)", [&id])
            .unwrap();
        (dir, store, leaf, id)
    }

    fn get_events(leaf: Option<&[u8]>) -> Request {
        Request {
            method: "GET".into(),
            target: "/map/api/events".into(),
            headers: vec![],
            body: vec![],
            verified_client_leaf: leaf.map(|b| b.to_vec()),
        }
    }

    #[test]
    fn enforces_method_auth_stop_capacity_and_store_unavailable() {
        let (_dir, store, leaf, _id) = setup_store();
        let gate = MapHttpGate::new("default-src 'none'".into());
        let hub = SseHub::default();

        // Method not allowed -> 405
        let post = Request {
            method: "POST".into(),
            target: "/map/api/events".into(),
            headers: vec![],
            body: vec![],
            verified_client_leaf: Some(leaf.clone()),
        };
        let HandlerOutput::Buffered(resp) =
            hub.handle_stream(store.clone(), &gate, post, |_| unreachable!())
        else {
            panic!("expected buffered 405");
        };
        assert_eq!(resp.status, 405);

        // Unauthenticated -> 401
        let HandlerOutput::Buffered(resp) =
            hub.handle_stream(store.clone(), &gate, get_events(None), |_| unreachable!())
        else {
            panic!("expected buffered 401");
        };
        assert_eq!(resp.status, 401);

        // Unregistered -> 403
        let HandlerOutput::Buffered(resp) = hub.handle_stream(
            store.clone(),
            &gate,
            get_events(Some(b"unregistered")),
            |_| unreachable!(),
        ) else {
            panic!("expected buffered 403");
        };
        assert_eq!(resp.status, 403);

        // Snapshot error -> 503 and slot released
        let HandlerOutput::Buffered(resp) =
            hub.handle_stream(store.clone(), &gate, get_events(Some(&leaf)), |_| Err(503))
        else {
            panic!("expected buffered 503");
        };
        assert_eq!(resp.status, 503);
        assert_eq!(hub.active_clients().load(Ordering::SeqCst), 0);

        // Capacity cap -> 503 when MAX_SSE_CLIENTS reached
        hub.active_clients()
            .store(MAX_SSE_CLIENTS, Ordering::SeqCst);
        let HandlerOutput::Buffered(resp) = hub.handle_stream(
            store.clone(),
            &gate,
            get_events(Some(&leaf)),
            |_| unreachable!(),
        ) else {
            panic!("expected buffered 503 at capacity");
        };
        assert_eq!(resp.status, 503);
        hub.active_clients().store(0, Ordering::SeqCst);

        // Shutdown flag set -> 503 before auth
        hub.shutdown();
        let HandlerOutput::Buffered(resp) =
            hub.handle_stream(store, &gate, get_events(Some(&leaf)), |_| unreachable!())
        else {
            panic!("expected buffered 503 after shutdown");
        };
        assert_eq!(resp.status, 503);
    }

    #[test]
    fn pushes_notified_updates_and_wakes_cleanly_on_shutdown() {
        let (_dir, store, _leaf, id) = setup_store();
        let hub = SseHub::default();
        let counter = Arc::new(AtomicU64::new(1));
        let sink = FakeSink::default();

        let hub_bg = hub.clone();
        let store_bg = store.clone();
        let id_bg = id.clone();
        let counter_bg = Arc::clone(&counter);
        let mut sink_bg = sink.clone();

        hub.active_clients().fetch_add(1, Ordering::SeqCst);
        let guard = SseClientGuard(hub.active_clients());
        let initial_rev = hub.notifier.revision();
        let initial = ViewerSnapshots {
            tracks: r#"{"v":1}"#.into(),
            chat: r#"{"m":[]}"#.into(),
            geofences: Some(r#"{"r":[]}"#.into()),
        };

        let thread = std::thread::spawn(move || {
            hub_bg.run_loop(
                &mut sink_bg,
                guard,
                &store_bg,
                &id_bg,
                "sse-unit-shutdown",
                None,
                None,
                initial_rev,
                initial,
                &move |_| {
                    let v = counter_bg.load(Ordering::SeqCst);
                    Ok(ViewerSnapshots {
                        tracks: format!(r#"{{"v":{v}}}"#),
                        chat: r#"{"m":[]}"#.into(),
                        geofences: Some(r#"{"r":[]}"#.into()),
                    })
                },
                StreamTimings {
                    wait_tick: Duration::from_secs(5),
                    resync_interval: Duration::from_secs(5),
                    keepalive_interval: Duration::from_secs(30),
                    write_timeout: Duration::from_secs(1),
                },
            );
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        while sink.frames_snapshot().len() < 3 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(sink.frames_snapshot().len(), 3);
        assert_eq!(hub.active_clients().load(Ordering::SeqCst), 1);

        // Notify change -> pushes only the changed `snapshot` frame (not unchanged chat/geofences)
        counter.store(2, Ordering::SeqCst);
        hub.notify_change();
        let deadline = Instant::now() + Duration::from_secs(2);
        while sink.frames_snapshot().len() < 4 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let frames = sink.frames_snapshot();
        assert_eq!(frames.len(), 4);
        assert_eq!(frames[3], "event: snapshot\ndata: {\"v\":2}\n\n");

        // Shutdown wakes immediately despite the 5s wait_tick and releases the slot
        let start = Instant::now();
        hub.shutdown();
        thread.join().unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "shutdown must wake condvar immediately"
        );
        assert_eq!(hub.active_clients().load(Ordering::SeqCst), 0);
    }

    #[test]
    fn tears_down_immediately_after_device_revocation() {
        let (_dir, store, _leaf, id) = setup_store();
        let hub = SseHub::default();
        let sink = FakeSink::default();

        let hub_bg = hub.clone();
        let store_bg = store.clone();
        let id_bg = id.clone();
        let mut sink_bg = sink.clone();

        hub.active_clients().fetch_add(1, Ordering::SeqCst);
        let guard = SseClientGuard(hub.active_clients());
        let initial_rev = hub.notifier.revision();
        let initial = ViewerSnapshots {
            tracks: r#"{"tracks":[]}"#.into(),
            chat: r#"{"messages":[]}"#.into(),
            geofences: None,
        };

        let thread = std::thread::spawn(move || {
            hub_bg.run_loop(
                &mut sink_bg,
                guard,
                &store_bg,
                &id_bg,
                "sse-unit-revoke",
                None,
                None,
                initial_rev,
                initial,
                &|_| {
                    Ok(ViewerSnapshots {
                        tracks: r#"{"tracks":["secret"]}"#.into(),
                        chat: r#"{"messages":[]}"#.into(),
                        geofences: None,
                    })
                },
                StreamTimings {
                    wait_tick: Duration::from_secs(5),
                    resync_interval: Duration::from_secs(5),
                    keepalive_interval: Duration::from_secs(30),
                    write_timeout: Duration::from_secs(1),
                },
            );
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        while sink.frames_snapshot().len() < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(sink.frames_snapshot().len(), 2);

        // Revoke device and wake hub -> loop exits WITHOUT sending post-revocation data
        store.set_enabled(&id, false).unwrap();
        hub.notify_change();
        thread.join().unwrap();

        assert_eq!(hub.active_clients().load(Ordering::SeqCst), 0);
        let frames = sink.frames_snapshot();
        assert_eq!(frames.len(), 2);
        assert!(frames.iter().all(|f| !f.contains("secret")));
    }
}
