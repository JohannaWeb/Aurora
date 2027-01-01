use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request};

use crate::fetch::{FetchDestination, Initiator};
use crate::identity::Identity;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::BlitzDocument;

pub(super) type NetCallback = Box<dyn FnOnce(Bytes, bool) + Send>;

type InFlightKey = (String, String);

/// Profile-scoped in-flight request coalescing for Blitz subresources.
///
/// Only active requests live here; completed bodies and freshness policy are
/// owned exclusively by `crate::fetch::cache` so `no-store`, expiry, 304
/// revalidation, and retry-after-failure all behave consistently.
static IN_FLIGHT: OnceLock<Mutex<BTreeMap<InFlightKey, Vec<NetCallback>>>> = OnceLock::new();

fn in_flight() -> std::sync::MutexGuard<'static, BTreeMap<InFlightKey, Vec<NetCallback>>> {
    IN_FLIGHT
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

const BLITZ_FETCH_WORKERS: usize = 6;

type FetchJob = Box<dyn FnOnce() + Send + 'static>;

/// Bounded worker pool for off-thread Blitz subresource fetches so a document
/// with hundreds of images/stylesheets never spawns unbounded OS threads.
fn dispatch_blitz_fetch(job: FetchJob) {
    static TX: OnceLock<std::sync::mpsc::Sender<FetchJob>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<FetchJob>();
        let rx = Arc::new(Mutex::new(rx));
        for idx in 0..BLITZ_FETCH_WORKERS {
            let rx = Arc::clone(&rx);
            let _ = std::thread::Builder::new()
                .name(format!("aurora-blitz-fetch-{idx}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let guard = rx.lock().unwrap_or_else(PoisonError::into_inner);
                            guard.recv()
                        };
                        match job {
                            Ok(job) => job(),
                            Err(_) => break,
                        }
                    }
                });
        }
        tx
    });
    if let Err(err) = tx.send(job) {
        (err.0)();
    }
}

/// Calls `done` with `(bytes, ok)` (empty bytes and `false` if it failed).
/// Capability checks always run before coalescing or transport I/O so an active
/// peer request never bypasses policy, and completed results/failures are never
/// pinned outside `crate::fetch::cache`.
pub(super) fn request_bytes(
    url: String,
    initiator: Initiator,
    identity: &Identity,
    done: NetCallback,
) {
    if let Err(err) = crate::fetch::authorize_url(&url, &identity.capabilities) {
        eprintln!("blitz fetch denied: {url}: {err}");
        done(Bytes::new(), false);
        return;
    }
    let key = (identity.did.clone(), url.clone());
    {
        let mut active = in_flight();
        if let Some(waiting) = active.get_mut(&key) {
            waiting.push(done);
            return;
        }
        active.insert(key.clone(), vec![done]);
    }
    let identity = identity.clone();
    let fetch = move || {
        let (bytes, ok) = match crate::fetch::fetch_shared_bytes(&url, &initiator, &identity) {
            Ok(shared) => (Bytes::from_owner(shared), true),
            Err(e) => {
                eprintln!("blitz fetch: {url}: {e}");
                (Bytes::new(), false)
            }
        };
        let waiting = in_flight().remove(&key).unwrap_or_default();
        for done in waiting {
            done(bytes.clone(), ok);
        }
    };
    // Script can observe when resources arrive, so a replay must not depend
    // on how fast a thread is. Its bytes come from disk.
    if crate::fetch::replay::start_time_ms().is_some() {
        fetch();
    } else {
        dispatch_blitz_fetch(Box::new(fetch));
    }
}

#[derive(Default)]
pub(super) struct NetResourceState {
    pub(super) in_flight: AtomicUsize,
    pub(super) delivered: AtomicBool,
}

pub(super) struct AuroraNetProvider {
    identity: Identity,
    document_url: Option<String>,
    state: Arc<NetResourceState>,
}

impl AuroraNetProvider {
    pub(super) fn new(
        identity: &Identity,
        document_url: Option<&str>,
        state: Arc<NetResourceState>,
    ) -> Arc<Self> {
        Arc::new(Self {
            identity: identity.clone(),
            document_url: document_url.map(str::to_string),
            state,
        })
    }
}

/// What the renderer wants the resource for. It marks stylesheets and images
/// with the `Accept` value of their destination; the rest are fonts.
fn destination(request: &Request) -> FetchDestination {
    let accept = request.headers.get("accept");
    match accept.map(|value| value.as_bytes()) {
        Some(value) if value.starts_with(b"text/css") => FetchDestination::Style,
        Some(value) if value.starts_with(b"image/") => FetchDestination::Image,
        _ => FetchDestination::Font,
    }
}

impl NetProvider for AuroraNetProvider {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.to_string();
        let resolved = url.clone();
        let initiator = Initiator::resource(self.document_url.as_deref(), destination(&request));
        let state = self.state.clone();
        state.in_flight.fetch_add(1, Ordering::AcqRel);
        request_bytes(
            url,
            initiator,
            &self.identity,
            Box::new(move |bytes, _ok| {
                handler.bytes(resolved, bytes);
                state.delivered.store(true, Ordering::Release);
                state.in_flight.fetch_sub(1, Ordering::AcqRel);
            }),
        );
    }
}

impl BlitzDocument {
    /// Whether render-blocking resources (stylesheets linked from `<head>`)
    /// are still loading. They are applied on the next `perform_layout`.
    pub fn has_pending_critical_resources(&self) -> bool {
        self.inner().has_pending_critical_resources()
    }

    /// Whether Blitz has any resource fetch in flight.
    pub fn has_pending_resources(&self) -> bool {
        self.healthy && self.net_state.in_flight.load(Ordering::Acquire) > 0
    }

    /// Waits until the resources being loaded are there, at most for `limit`,
    /// and lays the document out with them.
    pub(crate) fn wait_for_resources(&mut self, limit: std::time::Duration) {
        let start = std::time::Instant::now();
        while self.has_pending_resources() && start.elapsed() < limit {
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        self.ensure_resolved();
    }

    /// Whether a resource fetch delivered bytes/bitmap to Blitz since the last
    /// resolve, so `perform_layout` should run to ingest and paint it.
    pub fn has_delivered_resources(&self) -> bool {
        self.healthy && self.net_state.delivered.load(Ordering::Acquire)
    }
}
