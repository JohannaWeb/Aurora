//! Dedicated workers: scripts with a thread, an engine and a global object of
//! their own. They and the window that made them only share messages.
//! <https://html.spec.whatwg.org/multipage/workers.html>

mod scope;
mod script;
mod thread;

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use super::dom_exception::throw_dom_exception;
use super::navigator::interface::{
    EventHandler, event_handler, expose, inherit_event_target, operation,
};
use super::node_create::{private_key, v8_str};
use super::registry::NodeRegistry;
use super::runtime::inbox::Inbox;
use super::runtime::messages::{Parcel, transfer_list};
use super::runtime::{frames, type_error};
use super::templates::throw_illegal_invocation;

pub(super) use scope::{Parent, initialize, is_worker, parent};

const INTERFACE: &str = "Worker";
/// Every `Worker` has it: the number of its worker.
const ID: &str = "Worker.id";
const HANDLERS: [&str; 3] = ["onmessage", "onmessageerror", "onerror"];

/// Different for every worker of the process: windows find theirs by it.
static NEXT_ID: AtomicU32 = AtomicU32::new(1);

/// A worker that runs, as the window that made it has it. Dropping it stops
/// the worker.
pub(super) struct Worker {
    object: v8::Global<v8::Object>,
    engine: Arc<thread::Engine>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.engine.stop();
    }
}

/// Whether a worker of the window still has something to do.
pub(super) fn has_busy(registry: &NodeRegistry) -> bool {
    let workers = registry.workers.borrow();
    workers.values().any(|it| it.engine.inbox.is_busy())
}

pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    let name = v8_str(scope, INTERFACE);
    let template = v8::FunctionTemplate::builder(construct)
        .length(1)
        .build(scope);
    template.set_class_name(name);
    template.read_only_prototype();
    // Objects with a field can't be cloned.
    template
        .instance_template(scope)
        .set_internal_field_count(1);
    template.prototype_template(scope).set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    let Some(prototype) = expose(scope, global, template, INTERFACE) else {
        return;
    };
    inherit_event_target(scope, global, prototype, INTERFACE);
    operation(scope, prototype, "postMessage", 1, post_message, None);
    operation(scope, prototype, "terminate", 0, terminate, None);
    for name in HANDLERS {
        event_handler(scope, prototype, INTERFACE, name);
    }
}

/// <https://html.spec.whatwg.org/multipage/workers.html#dom-worker>
fn construct(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let problem = if !args.is_construct_call() {
        "Please use the 'new' operator, this DOM object constructor cannot be called as a function."
    } else if args.length() == 0 {
        "1 argument required, but only 0 present."
    } else {
        ""
    };
    if !problem.is_empty() {
        let message = format!("Failed to construct 'Worker': {problem}");
        return type_error(scope, &message);
    }
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let Some(text) = args.get(0).to_string(scope) else {
        return;
    };
    let text = text.to_rust_string_lossy(scope);
    let Some(name) = name_option(scope, args.get(1)) else {
        return;
    };
    let Ok(url) = registry.base_url().join(&text) else {
        let message = format!("Failed to construct 'Worker': '{text}' is not a valid URL.");
        return throw_dom_exception(scope, "SyntaxError", &message);
    };
    let origin = registry.origin_url();
    let is_own = matches!(url.scheme(), "blob" | "data")
        || crate::fetch::origin_policy::is_same_origin(&url, &origin);
    if !is_own {
        let origin = url::quirks::origin(&origin);
        let message = format!(
            "Failed to construct 'Worker': Script at '{url}' cannot be accessed from origin '{origin}'."
        );
        return throw_dom_exception(scope, "SecurityError", &message);
    }

    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let object = args.this();
    let key = private_key(scope, ID);
    let number = v8::Integer::new_from_unsigned(scope, id).into();
    object.set_private(scope, key, number);
    for name in HANDLERS {
        EventHandler::new(scope, INTERFACE, name).start(scope, object);
    }
    // The page may revoke the URL right after this.
    let source = script::object_url(scope, url.as_str());
    let engine = thread::start(thread::Start {
        parent: Parent::new(Inbox::current(scope), id),
        source,
        name,
        has_opaque_origin: registry.frame_policy.opaque_origin || url.scheme() == "data",
        origin: (url.scheme() == "blob").then_some(origin),
        url,
        capabilities: registry.capabilities.borrow().clone(),
        profile: registry.profile.clone(),
    });
    let object = v8::Global::new(scope, object);
    let worker = Worker { object, engine };
    registry.workers.borrow_mut().insert(id, worker);
}

/// The `name` in the options; `None` with an exception pending.
///
/// The `type` isn't even read. Pages find out with a getter whether a browser
/// knows workers that are modules, and Aurora doesn't run those yet.
fn name_option(scope: &mut v8::PinScope<'_, '_>, options: v8::Local<v8::Value>) -> Option<String> {
    let Ok(options) = v8::Local::<v8::Object>::try_from(options) else {
        return Some(String::new());
    };
    let name = options.get(scope, v8_str(scope, "name").into())?;
    if name.is_undefined() {
        return Some(String::new());
    }
    Some(name.to_string(scope)?.to_rust_string_lossy(scope))
}

/// The number of the worker behind `this`; throws if it is no `Worker`.
fn receiver(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments) -> Option<u32> {
    let key = private_key(scope, ID);
    let id = args.this().get_private(scope, key);
    let id = id.and_then(|id| v8::Local::<v8::Uint32>::try_from(id).ok());
    if id.is_none() {
        throw_illegal_invocation(scope);
    }
    id.map(|id| id.value())
}

fn post_message<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    _: v8::ReturnValue,
) {
    let Some(id) = receiver(scope, &args) else {
        return;
    };
    let Some(parcel) = pack(scope, &args, INTERFACE) else {
        return;
    };
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    // Nobody gets it if the worker was stopped.
    if let Some(worker) = registry.workers.borrow().get(&id) {
        worker.engine.inbox.post(move |scope| {
            let global = v8::undefined(scope).into();
            parcel.deliver(scope, global);
        });
    }
}

/// What a `postMessage` of `interface` sends; `None` with an exception pending.
fn pack<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments<'s>,
    interface: &str,
) -> Option<Parcel> {
    if args.length() == 0 {
        let message = format!(
            "Failed to execute 'postMessage' on '{interface}': \
             1 argument required, but only 0 present."
        );
        type_error(scope, &message);
        return None;
    }
    let transfer = transfer_list(scope, args.get(1))?;
    Parcel::pack(scope, args.get(0), transfer)
}

fn terminate(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if let Some(id) = receiver(scope, &args) {
        forget(scope, id);
    }
}

/// Removes the worker `id`, which stops it. Its messages that weren't
/// delivered yet have nowhere to go then.
fn forget(scope: &mut v8::PinScope<'_, '_>, id: u32) {
    for registry in windows(scope) {
        let worker = registry.workers.borrow_mut().remove(&id);
        drop(worker);
    }
}

/// The window of the page that `scope` is in, and those of its frames.
fn windows(scope: &mut v8::PinScope<'_, '_>) -> Vec<Rc<NodeRegistry>> {
    let Some(own) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return Vec::new();
    };
    let frames = frames::descendants(&own).map(|frame| frame.registry.clone());
    let frames: Vec<_> = frames.collect();
    std::iter::once(own).chain(frames).collect()
}

/// Has `act` deal with the object of the worker `id`, in its own window, if
/// the worker wasn't stopped.
fn with_object(
    scope: &mut v8::PinScope<'_, '_>,
    id: u32,
    act: impl for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i>, v8::Local<'s, v8::Object>),
) {
    let object = windows(scope).into_iter().find_map(|registry| {
        let workers = registry.workers.borrow();
        workers.get(&id).map(|worker| worker.object.clone())
    });
    let Some(object) = object.map(|object| v8::Local::new(scope, object)) else {
        return;
    };
    if let Some(context) = object.get_creation_context(scope) {
        let scope = &mut v8::ContextScope::new(scope, context);
        act(scope, object);
    }
}
