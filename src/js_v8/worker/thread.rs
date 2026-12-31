//! A worker's thread: it starts the engine, runs the script, and then what
//! arrives until the worker is stopped.

use std::sync::{Arc, OnceLock};

use url::Url;

use super::scope::Parent;
use super::script;
use crate::fetch::Initiator;
use crate::fetch::profile::ProfileContext;
use crate::identity::Capabilities;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;
use crate::js_v8::history::fire_at;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::runtime::inbox::Inbox;

/// As much as a window's thread has.
const STACK_BYTES: usize = 8 * 1024 * 1024;

/// What a new worker starts with.
pub(super) struct Start {
    pub(super) parent: Parent,
    pub(super) url: Url,
    /// The script, if that isn't to be downloaded.
    pub(super) source: Option<String>,
    pub(super) name: String,
    /// Whose origin the worker has, if its URL doesn't say.
    pub(super) origin: Option<Url>,
    pub(super) has_opaque_origin: bool,
    pub(super) capabilities: Capabilities,
    pub(super) profile: ProfileContext,
}

/// What other threads have of a worker's engine.
pub(super) struct Engine {
    pub(super) inbox: Arc<Inbox>,
    isolate: OnceLock<v8::IsolateHandle>,
}

impl Engine {
    /// Ends the worker, even in the middle of a script.
    pub(super) fn stop(&self) {
        self.inbox.close();
        if let Some(isolate) = self.isolate.get() {
            isolate.terminate_execution();
        }
    }
}

pub(super) fn start(start: Start) -> Arc<Engine> {
    let engine = Arc::new(Engine {
        inbox: Arc::new(Inbox::for_worker()),
        isolate: OnceLock::new(),
    });
    let ending = Ending {
        engine: engine.clone(),
        parent: start.parent.clone(),
    };
    let thread = std::thread::Builder::new()
        .name("worker".to_string())
        .stack_size(STACK_BYTES)
        .spawn(move || run(start, &ending.engine));
    if let Err(error) = thread {
        log::warn!(target: "aurora::js", "a worker has no thread: {error}");
    }
    engine
}

/// Tells the window when the thread ends, whatever the reason.
struct Ending {
    engine: Arc<Engine>,
    parent: Parent,
}

impl Drop for Ending {
    fn drop(&mut self) {
        self.engine.inbox.close();
        self.parent.forget();
    }
}

/// <https://html.spec.whatwg.org/multipage/workers.html#run-a-worker>
fn run(start: Start, engine: &Engine) {
    let page = start.origin.as_ref().unwrap_or(&start.url);
    let source = match start.source {
        Some(source) => Ok(source),
        None => {
            let initiator = Initiator::worker(page.as_str());
            script::fetch(&start.url, &initiator, &start.capabilities)
        }
    };
    let source = match source {
        Ok(source) => source,
        Err(error) => {
            log::warn!(target: "aurora::js", "worker {}: {error}", start.url);
            start.parent.post(|scope, worker| {
                fire_at(scope, worker, "Event", "error", &[]);
            });
            return;
        }
    };
    if engine.inbox.is_closed() {
        return;
    }

    let mut registry = NodeRegistry::with_profile(start.profile);
    registry.frame_policy.opaque_origin = start.has_opaque_origin;
    registry.creator_url = start.origin;
    registry.ready_state.set("complete");
    *registry.capabilities.borrow_mut() = start.capabilities;
    *registry.target_name.borrow_mut() = Some(start.name);
    *registry.url.borrow_mut() = start.url.clone();
    let mut runtime = V8Runtime::for_worker(registry, engine.inbox.clone(), start.parent);
    let _ = engine.isolate.set(runtime.isolate_handle());

    if !engine.inbox.is_closed() {
        // The window hears about an exception; see `script_errors`.
        let _ = runtime.execute_script_at(&source, start.url.as_str());
    }
    drop(source);
    while !engine.inbox.is_closed() {
        runtime.run_worker_tasks();
        engine.inbox.wait(runtime.next_deadline());
    }
}
