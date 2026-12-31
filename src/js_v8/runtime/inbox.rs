//! What other threads leave for an engine to do on its own thread. V8 compiles
//! WebAssembly and collects garbage in the background, and has the engine
//! finish either in a task.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Where the tasks for an engine wait.
#[derive(Default)]
pub(super) struct Inbox(Mutex<Tasks>);

#[derive(Default)]
struct Tasks {
    ready: VecDeque<v8::Task>,
    /// Housekeeping that V8 wants done after a while. Nothing wakes the engine
    /// for it: the next turn after that time is soon enough.
    delayed: Vec<(Instant, v8::Task)>,
}

/// The inboxes by the address of their isolate.
static INBOXES: LazyLock<Mutex<HashMap<usize, Arc<Inbox>>>> = LazyLock::new(Mutex::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inbox {
    pub(super) fn has_ready(&self) -> bool {
        !lock(&self.0).ready.is_empty()
    }

    /// Runs the tasks that wait now, with the isolate entered.
    pub(super) fn run(&self, isolate: &mut v8::Isolate) -> bool {
        let tasks: Vec<_> = {
            let mut tasks = lock(&self.0);
            let now = crate::clock::now();
            let due = tasks.delayed.extract_if(.., |(at, _)| *at <= now);
            let due: Vec<_> = due.map(|(_, task)| task).collect();
            tasks.ready.drain(..).chain(due).collect()
        };
        let ran = !tasks.is_empty();
        for task in tasks {
            task.run();
            isolate.perform_microtask_checkpoint();
        }
        ran
    }

    /// Drops the tasks without running them.
    pub(super) fn clear(&self) {
        let tasks = std::mem::take(&mut *lock(&self.0));
        drop(tasks);
    }
}

/// The inbox of an isolate, until this is dropped, which has to be after the
/// isolate is.
pub(super) struct Registered {
    isolate: usize,
    inbox: Arc<Inbox>,
}

impl Registered {
    pub(super) fn new(isolate: &v8::Isolate) -> Self {
        // Safety: only the address is used, and `UnsafeRawIsolatePtr` is a
        // transparent wrapper around it.
        let isolate = unsafe {
            std::mem::transmute::<v8::UnsafeRawIsolatePtr, usize>(isolate.as_raw_isolate_ptr())
        };
        Self {
            isolate,
            inbox: of(isolate),
        }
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

fn of(isolate: usize) -> Arc<Inbox> {
    lock(&INBOXES).entry(isolate).or_default().clone()
}

/// Has V8 leave its tasks in the inboxes.
pub(super) struct Platform;

impl Platform {
    fn post(isolate: *mut c_void, task: v8::Task) {
        lock(&of(isolate as usize).0).ready.push_back(task);
        crate::wake::window();
    }

    fn post_later(isolate: *mut c_void, task: v8::Task, delay: f64) {
        let delay = Duration::try_from_secs_f64(delay).unwrap_or_default();
        let due = crate::clock::now() + delay;
        lock(&of(isolate as usize).0).delayed.push((due, task));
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
