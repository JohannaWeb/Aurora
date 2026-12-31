//! What other threads leave for an engine to do on its own thread: messages
//! between a page and its workers, and V8's own tasks. V8 compiles WebAssembly
//! and collects garbage in the background, and has the engine finish either.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

type Script = Box<dyn FnOnce(&mut v8::PinScope<'_, '_>) + Send>;

enum Task {
    V8(v8::Task),
    /// Runs in the engine's main context.
    Script(Script),
}

/// Where the tasks for an engine wait.
#[derive(Default)]
pub(in crate::js_v8) struct Inbox {
    tasks: Mutex<Tasks>,
    arrived: Condvar,
    /// The engine is a worker's: its thread waits here, and not in the
    /// window's event loop.
    is_worker: bool,
}

#[derive(Default)]
struct Tasks {
    ready: VecDeque<Task>,
    /// Housekeeping that V8 wants done after a while. Nothing wakes the engine
    /// for it: the next turn after that time is soon enough.
    delayed: Vec<(Instant, v8::Task)>,
    /// The engine sleeps until something arrives.
    is_idle: bool,
    /// The engine is gone, or about to go.
    is_closed: bool,
}

/// The inboxes by the address of their isolate.
static INBOXES: LazyLock<Mutex<HashMap<usize, Arc<Inbox>>>> = LazyLock::new(Mutex::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inbox {
    pub(in crate::js_v8) fn for_worker() -> Self {
        Self {
            is_worker: true,
            ..Default::default()
        }
    }

    /// The inbox of the engine that runs here.
    pub(in crate::js_v8) fn current(scope: &v8::PinScope<'_, '_>) -> Arc<Self> {
        of(address(scope))
    }

    /// Has the engine run `script` in a task of its own.
    pub(in crate::js_v8) fn post(
        &self,
        script: impl FnOnce(&mut v8::PinScope<'_, '_>) + Send + 'static,
    ) {
        self.push(Task::Script(Box::new(script)));
    }

    fn push(&self, task: Task) {
        let mut tasks = lock(&self.tasks);
        if tasks.is_closed {
            // What it holds may lock this again when it goes.
            drop(tasks);
            return;
        }
        tasks.ready.push_back(task);
        drop(tasks);
        if self.is_worker {
            self.arrived.notify_one();
        } else {
            crate::wake::window();
        }
    }

    pub(super) fn has_ready(&self) -> bool {
        !lock(&self.tasks).ready.is_empty()
    }

    /// Whether the engine still has something to do, now or later.
    pub(in crate::js_v8) fn is_busy(&self) -> bool {
        let tasks = lock(&self.tasks);
        !tasks.is_closed && !(tasks.is_idle && tasks.ready.is_empty())
    }

    /// Runs the tasks that are ready now, with the isolate entered; those left
    /// at `until` stay for the next turn. Returns whether any was a script:
    /// V8's own are mostly housekeeping, which is nothing new to the page.
    pub(super) fn run(
        &self,
        isolate: &mut v8::OwnedIsolate,
        context: &v8::Global<v8::Context>,
        until: Option<Instant>,
    ) -> bool {
        let mut ran_script = false;
        let count = lock(&self.tasks).take_due();
        for _ in 0..count {
            let Some(task) = lock(&self.tasks).ready.pop_front() else {
                break;
            };
            match task {
                Task::V8(task) => task.run(),
                Task::Script(script) => {
                    v8::scope_with_context!(let scope, &mut *isolate, context);
                    script(scope);
                    ran_script = true;
                }
            }
            isolate.perform_microtask_checkpoint();
            if until.is_some_and(|until| crate::clock::now() >= until) {
                break;
            }
        }
        ran_script
    }

    /// Sleeps until `deadline`, or until something arrives.
    pub(in crate::js_v8) fn wait(&self, deadline: Option<Instant>) {
        let mut tasks = lock(&self.tasks);
        if tasks.is_closed || !tasks.ready.is_empty() {
            return;
        }
        let Some(deadline) = deadline else {
            tasks.is_idle = true;
            let waited = self.arrived.wait(tasks);
            waited.unwrap_or_else(PoisonError::into_inner).is_idle = false;
            return;
        };
        let mut time = deadline.saturating_duration_since(crate::clock::now());
        if crate::clock::is_standing() {
            // The page moves that clock, not the time that passes here.
            time = time.min(Duration::from_millis(1));
        }
        drop(self.arrived.wait_timeout(tasks, time));
    }

    /// Drops the tasks without running them, and those that come after.
    pub(in crate::js_v8) fn close(&self) {
        let left = std::mem::replace(
            &mut *lock(&self.tasks),
            Tasks {
                is_closed: true,
                ..Default::default()
            },
        );
        self.arrived.notify_one();
        drop(left);
    }

    pub(in crate::js_v8) fn is_closed(&self) -> bool {
        lock(&self.tasks).is_closed
    }
}

impl Tasks {
    /// Moves the housekeeping that is due to the tasks that are ready, and
    /// returns how many those are.
    fn take_due(&mut self) -> usize {
        if !self.delayed.is_empty() {
            let now = crate::clock::now();
            let due = self.delayed.extract_if(.., |(at, _)| *at <= now);
            self.ready.extend(due.map(|(_, task)| Task::V8(task)));
        }
        self.ready.len()
    }
}

/// The inbox of an isolate, until this is dropped, which has to be after the
/// isolate is.
pub(super) struct Registered {
    isolate: usize,
    inbox: Arc<Inbox>,
}

impl Registered {
    /// Makes `inbox` the one of a new isolate.
    pub(super) fn new(isolate: &v8::Isolate, inbox: Arc<Inbox>) -> Self {
        let isolate = address(isolate);
        let early = lock(&INBOXES).insert(isolate, inbox.clone());
        if let Some(early) = early {
            // V8 posted these while it made the isolate.
            let early = std::mem::take(&mut *lock(&early.tasks));
            let mut tasks = lock(&inbox.tasks);
            tasks.ready.extend(early.ready);
            tasks.delayed.extend(early.delayed);
        }
        Self { isolate, inbox }
    }
}

impl std::ops::Deref for Registered {
    type Target = Inbox;

    fn deref(&self) -> &Inbox {
        &self.inbox
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        // Another isolate may get the address.
        lock(&INBOXES).remove(&self.isolate);
    }
}

fn address(isolate: &v8::Isolate) -> usize {
    // Safety: only the address is used, and `UnsafeRawIsolatePtr` is a
    // transparent wrapper around it.
    unsafe { std::mem::transmute::<v8::UnsafeRawIsolatePtr, usize>(isolate.as_raw_isolate_ptr()) }
}

fn of(isolate: usize) -> Arc<Inbox> {
    lock(&INBOXES).entry(isolate).or_default().clone()
}

/// Has V8 leave its tasks in the inboxes.
pub(super) struct Platform;

impl Platform {
    fn post(isolate: *mut c_void, task: v8::Task) {
        of(isolate as usize).push(Task::V8(task));
    }

    fn post_later(isolate: *mut c_void, task: v8::Task, delay: f64) {
        let delay = Duration::try_from_secs_f64(delay).unwrap_or_default();
        let due = crate::clock::now() + delay;
        let inbox = of(isolate as usize);
        let mut tasks = lock(&inbox.tasks);
        if !tasks.is_closed {
            tasks.delayed.push((due, task));
        }
    }
}

impl v8::PlatformImpl for Platform {
    fn post_task(&self, isolate: *mut c_void, task: v8::Task) {
        Self::post(isolate, task);
    }

    fn post_non_nestable_task(&self, isolate: *mut c_void, task: v8::Task) {
        Self::post(isolate, task);
    }

    fn post_delayed_task(&self, isolate: *mut c_void, task: v8::Task, delay: f64) {
        Self::post_later(isolate, task, delay);
    }

    fn post_non_nestable_delayed_task(&self, isolate: *mut c_void, task: v8::Task, delay: f64) {
        Self::post_later(isolate, task, delay);
    }

    /// Not asked for: the platform is made without support for idle tasks.
    fn post_idle_task(&self, _: *mut c_void, _: v8::IdleTask) {}
}
