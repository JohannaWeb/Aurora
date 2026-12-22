//! Media element tasks: events, and what becomes of `play()` promises.

use super::{Steps, resource, run, run_stable_steps};
use crate::dom::NodePtr;
use crate::js_v8::capture::{TimerEntry, WindowCapture};
use crate::js_v8::dom_impl::fire_event;
use crate::js_v8::internals;
use crate::js_v8::registry::NodeRegistry;
use crate::media::element::{ABORT_ERROR, NOT_SUPPORTED_ERROR, Task};
use std::cell::RefCell;
use std::rc::Rc;

const RUN_TASK: &str = "__aurora_media_task__";
pub(super) const STABLE_STATE: &str = "__aurora_media_stable_state__";

pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    internals::set_fn(scope, RUN_TASK, run_task);
    internals::set_fn(scope, STABLE_STATE, stable_state);
}

/// Run task `task` of element `id` from the event loop, in order with timers
/// and with the tasks of `MediaSource`.
pub(super) fn schedule(scope: &mut v8::PinScope<'_, '_>, id: u32, task: u64) {
    let window = scope
        .get_current_context()
        .get_slot::<RefCell<WindowCapture>>();
    let (Some(window), Some(callback)) = (window, internals::hook(scope, RUN_TASK)) else {
        return;
    };
    let arguments = [f64::from(id), task as f64].map(|id| {
        let id: v8::Local<v8::Value> = v8::Number::new(scope, id).into();
        v8::Global::new(scope, id)
    });
    window.borrow_mut().add_timer(TimerEntry {
        callback: v8::Global::new(scope, callback),
        arguments: arguments.into(),
        deadline: crate::clock::now(),
        interval: None,
    });
}

/// Settle promises that `play()` returned.
pub(super) fn settle(
    scope: &mut v8::PinScope<'_, '_>,
    plays: Vec<v8::Global<v8::PromiseResolver>>,
    error: Option<&'static str>,
) {
    for play in plays {
        let play = v8::Local::new(scope, play);
        let _ = match error {
            None => {
                let undefined = v8::undefined(scope);
                play.resolve(scope, undefined.into())
            }
            Some(name) => {
                let message = match name {
                    ABORT_ERROR => "The play() request was interrupted.",
                    _ => "The element has no supported sources.",
                };
                match crate::js_v8::dom_exception::create(scope, name, message) {
                    Some(error) => play.reject(scope, error),
                    None => return,
                }
            }
        };
    }
}

fn stable_state(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() {
        run_stable_steps(scope, &registry);
    }
}

/// `(element id, task id)`: run that task.
fn run_task(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let task = args.get(1).integer_value(scope).unwrap_or(0) as u64;
    // `None` for a cancelled task.
    if let Some(Some(task)) = run(scope, &registry, id, |steps| steps.take_task(task))
        && let Some(node) = super::node_of(&registry, id)
    {
        perform(scope, &registry, id, &node, task);
    }
}

fn perform(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    id: u32,
    node: &NodePtr,
    task: Task<v8::Global<v8::PromiseResolver>>,
) {
    match task {
        Task::Fire(event) => fire_event(scope, registry, node, event),
        Task::Playing(plays) => {
            fire_event(scope, registry, node, "playing");
            settle(scope, plays, None);
        }
        Task::Resolve(plays) => settle(scope, plays, None),
        Task::Paused(plays) => {
            fire_event(scope, registry, node, "timeupdate");
            fire_event(scope, registry, node, "pause");
            settle(scope, plays, Some(ABORT_ERROR));
        }
        Task::PauseAtEnd => {
            if let Some(Some(plays)) = run(scope, registry, id, Steps::pause_at_end) {
                fire_event(scope, registry, node, "pause");
                settle(scope, plays, Some(ABORT_ERROR));
            }
        }
        Task::NotSupported { plays, message } => {
            run(scope, registry, id, |steps| steps.not_supported(message));
            fire_event(scope, registry, node, "error");
            settle(scope, plays, Some(NOT_SUPPORTED_ERROR));
        }
        Task::Attach => resource::attach(scope, registry, id),
        Task::SourceFailed => resource::source_failed(scope, registry, id),
    }
}
