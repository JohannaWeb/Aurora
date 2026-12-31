//! `MessageChannel` and `MessagePort`:
//! <https://html.spec.whatwg.org/multipage/web-messaging.html#message-channels>.
//!
//! Each message is a task of its own, in the window that its port belongs to.
//! Schedulers rely on that: they post themselves a message to let everything
//! else have a turn before they go on.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use super::ce_interface::type_error;
use super::messages::Content;
use super::{WindowCapture, v8_str};
use crate::js_v8::dom_exception::throw_dom_exception;
use crate::js_v8::location::{accessor, interface_template};
use crate::js_v8::navigator::interface::{
    EventHandler, event_handler, expose, handler_get, handler_set, inherit_event_target, operation,
};
use crate::js_v8::node_create::private_key;
use crate::js_v8::receiver::in_own_window;
use crate::js_v8::templates::throw_illegal_invocation;

type Scope<'a, 's, 'i> = &'a mut v8::PinScope<'s, 'i>;
type Args<'s> = v8::FunctionCallbackArguments<'s>;

/// Every port has it: the port at the other end, `null` if that one is
/// closed, or `false` if this one is closed or was moved elsewhere.
const PEER: &str = "MessagePort.peer";
/// Whether the port's messages are delivered. Until then they wait.
const STARTED: &str = "MessagePort.started";

/// The messages on their way to a window's ports.
#[derive(Default)]
pub(in crate::js_v8) struct PortMessages {
    ready: VecDeque<PortMessage>,
    /// Those of ports that weren't started, for as long as the window lives.
    waiting: Vec<PortMessage>,
}

struct PortMessage {
    port: v8::Global<v8::Object>,
    content: Content,
}

impl PortMessages {
    pub(super) fn has_ready(&self) -> bool {
        !self.ready.is_empty()
    }
}

/// What the ports of a window are made from.
struct PortTemplate(v8::Global<v8::ObjectTemplate>);

pub(super) fn install(scope: Scope) {
    let context = scope.get_current_context();
    let global = context.global(scope);

    let port = interface_template(scope, "MessagePort");
    let instance = port.instance_template(scope);
    // Objects with a field can't be cloned.
    instance.set_internal_field_count(1);
    context.set_slot(Rc::new(PortTemplate(v8::Global::new(scope, instance))));
    let Some(prototype) = expose(scope, global, port, "MessagePort") else {
        return;
    };
    inherit_event_target(scope, global, prototype, "MessagePort");
    operation(scope, prototype, "postMessage", 1, post_message, None);
    operation(scope, prototype, "start", 0, start, None);
    operation(scope, prototype, "close", 0, close, None);
    event_handler(scope, prototype, "MessagePort", "onmessageerror");
    let key = v8_str(scope, "MessagePort.onmessage");
    let getter = in_own_window(handler_get);
    let setter = Some(in_own_window(set_onmessage));
    let data = Some(key.into());
    accessor(scope, prototype, "onmessage", getter, setter, data, true);

    let name = v8_str(scope, "MessageChannel");
    let channel = v8::FunctionTemplate::builder(new_channel).build(scope);
    channel.set_class_name(name);
    channel.read_only_prototype();
    channel.instance_template(scope).set_internal_field_count(1);
    channel.prototype_template(scope).set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    let Some(prototype) = expose(scope, global, channel, "MessageChannel") else {
        return;
    };
    for name in ["port1", "port2"] {
        let data = v8_str(scope, name).into();
        let getter = in_own_window(channel_port);
        accessor(scope, prototype, name, getter, None, Some(data), true);
    }
}

/// The key of a channel's port: `port1` or `port2`.
fn port_key<'s>(scope: Scope<'_, 's, '_>, name: &str) -> v8::Local<'s, v8::Private> {
    private_key(scope, &format!("MessageChannel.{name}"))
}

fn new_channel(scope: Scope, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    if !args.is_construct_call() {
        let message = "Failed to construct 'MessageChannel': Please use the 'new' operator, \
             this DOM object constructor cannot be called as a function.";
        return type_error(scope, message);
    }
    let (Some(first), Some(second)) = (new_port(scope), new_port(scope)) else {
        return;
    };
    entangle(scope, first, second);
    for (name, port) in [("port1", first), ("port2", second)] {
        let key = port_key(scope, name);
        args.this().set_private(scope, key, port.into());
    }
}

fn channel_port<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let name = args.data().to_rust_string_lossy(scope);
    let key = port_key(scope, &name);
    match args.this().get_private(scope, key) {
        Some(port) if port.is_object() => rv.set(port),
        _ => throw_illegal_invocation(scope),
    }
}

/// A port of the current window, not connected to any other.
fn new_port<'s>(scope: Scope<'_, 's, '_>) -> Option<v8::Local<'s, v8::Object>> {
    let template = scope.get_current_context().get_slot::<PortTemplate>()?;
    let port = v8::Local::new(scope, &template.0).new_instance(scope)?;
    let null = v8::null(scope).into();
    set(scope, port, PEER, null);
    for name in ["onmessage", "onmessageerror"] {
        EventHandler::new(scope, "MessagePort", name).start(scope, port);
    }
    Some(port)
}

fn set(scope: Scope, port: v8::Local<v8::Object>, key: &str, value: v8::Local<v8::Value>) {
    let key = private_key(scope, key);
    port.set_private(scope, key, value);
}

fn get<'s>(
    scope: Scope<'_, 's, '_>,
    port: v8::Local<v8::Object>,
    key: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let key = private_key(scope, key);
    port.get_private(scope, key)
}

fn entangle(scope: Scope, first: v8::Local<v8::Object>, second: v8::Local<v8::Object>) {
    set(scope, first, PEER, second.into());
    set(scope, second, PEER, first.into());
}

/// The port at the other end, unless either end is closed.
fn peer<'s>(
    scope: Scope<'_, 's, '_>,
    port: v8::Local<v8::Object>,
) -> Option<v8::Local<'s, v8::Object>> {
    v8::Local::<v8::Object>::try_from(get(scope, port, PEER)?).ok()
}

/// `value` as a port of any window, if it is one.
pub(super) fn as_port<'s>(
    scope: Scope<'_, 's, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Option<v8::Local<'s, v8::Object>> {
    let port = v8::Local::<v8::Object>::try_from(value).ok()?;
    let is_port = !get(scope, port, PEER)?.is_undefined();
    is_port.then_some(port)
}

/// Whether `port` can go to another window: it wasn't closed or moved yet.
pub(super) fn can_move(scope: Scope, port: v8::Local<v8::Object>) -> bool {
    get(scope, port, PEER).is_some_and(|peer| !peer.is_false())
}

/// Moves `port` to the window `target`: a new port there takes its place, with
/// the messages that weren't delivered yet.
pub(super) fn move_to<'s>(
    scope: Scope<'_, 's, '_>,
    port: v8::Local<'s, v8::Object>,
    target: v8::Local<'s, v8::Context>,
) -> Option<v8::Global<v8::Object>> {
    let moved = {
        let scope = &mut v8::ContextScope::new(scope, target);
        new_port(scope)?
    };
    if let Some(peer) = peer(scope, port) {
        entangle(scope, moved, peer);
    }
    let gone = v8::Boolean::new(scope, false).into();
    set(scope, port, PEER, gone);
    let moved = v8::Global::new(scope, moved);
    let left = window_of(scope, port).map(|window| {
        let mut messages = window.borrow_mut();
        let mut left = take(&mut messages.port_messages.ready, port);
        left.extend(take(&mut messages.port_messages.waiting, port));
        left
    });
    if let Some(window) = target.get_slot::<RefCell<WindowCapture>>() {
        let messages = left.into_iter().flatten().map(|message| PortMessage {
            port: moved.clone(),
            ..message
        });
        window.borrow_mut().port_messages.waiting.extend(messages);
    }
    Some(moved)
}

/// Removes the messages for `port` from `messages`.
fn take<Q>(messages: &mut Q, port: v8::Local<v8::Object>) -> Vec<PortMessage>
where
    Q: Default + IntoIterator<Item = PortMessage> + Extend<PortMessage>,
{
    let (taken, rest): (Vec<_>, Vec<_>) = std::mem::take(messages)
        .into_iter()
        .partition(|message| message.port == port);
    messages.extend(rest);
    taken
}

fn window_of(scope: Scope, port: v8::Local<v8::Object>) -> Option<Rc<RefCell<WindowCapture>>> {
    port.get_creation_context(scope)?
        .get_slot::<RefCell<WindowCapture>>()
}

/// `this` as a port; throws if it is none.
fn receiver<'s>(scope: Scope<'_, 's, '_>, args: &Args<'s>) -> Option<v8::Local<'s, v8::Object>> {
    let port = as_port(scope, args.this().into());
    if port.is_none() {
        throw_illegal_invocation(scope);
    }
    port
}

/// <https://html.spec.whatwg.org/multipage/web-messaging.html#message-port-post-message-steps>
fn post_message<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    let Some(port) = receiver(scope, &args) else {
        return;
    };
    if args.length() == 0 {
        let message = "Failed to execute 'postMessage' on 'MessagePort': \
             1 argument required, but only 0 present.";
        return type_error(scope, message);
    }
    // Either the list itself or a dictionary with it.
    let mut transfer = args.get(1);
    if transfer.is_null() {
        transfer = v8::undefined(scope).into();
    } else if !transfer.is_array()
        && let Ok(options) = v8::Local::<v8::Object>::try_from(transfer)
    {
        let Some(list) = options.get(scope, v8_str(scope, "transfer").into()) else {
            return;
        };
        transfer = list;
    }
    if let Ok(list) = v8::Local::<v8::Array>::try_from(transfer) {
        for index in 0..list.length() {
            if list.get_index(scope, index) == Some(port.into()) {
                let message = "A port can't be sent through itself.";
                return throw_dom_exception(scope, "DataCloneError", message);
            }
        }
    }
    let target = peer(scope, port).and_then(|peer| peer.get_creation_context(scope));
    let target = target.unwrap_or_else(|| scope.get_current_context());
    let Some(content) = Content::pack(scope, args.get(0), transfer, target) else {
        return;
    };
    // Asked again: copying the message may have run a getter that closed it.
    let Some(peer) = peer(scope, port) else {
        return;
    };
    let started = get(scope, peer, STARTED).is_some_and(|started| started.is_true());
    if let Some(window) = window_of(scope, peer) {
        let port = v8::Global::new(scope, peer);
        let message = PortMessage { port, content };
        let messages = &mut window.borrow_mut().port_messages;
        match started {
            true => messages.ready.push_back(message),
            false => messages.waiting.push(message),
        }
    }
}

fn start<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    if let Some(port) = receiver(scope, &args) {
        start_port(scope, port);
    }
}

fn start_port(scope: Scope, port: v8::Local<v8::Object>) {
    let started = v8::Boolean::new(scope, true).into();
    set(scope, port, STARTED, started);
    if let Some(window) = window_of(scope, port) {
        let messages = &mut window.borrow_mut().port_messages;
        let waited = take(&mut messages.waiting, port);
        messages.ready.extend(waited);
    }
}

/// Messages that were sent already still arrive.
fn close<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    let Some(port) = receiver(scope, &args) else {
        return;
    };
    if let Some(peer) = peer(scope, port) {
        let null = v8::null(scope).into();
        set(scope, peer, PEER, null);
    }
    let closed = v8::Boolean::new(scope, false).into();
    set(scope, port, PEER, closed);
}

/// Setting it also starts the port.
fn set_onmessage<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, rv: v8::ReturnValue) {
    let Some(port) = receiver(scope, &args) else {
        return;
    };
    handler_set(scope, args, rv);
    start_port(scope, port);
}

/// Fires the messages that are ready now; those sent meanwhile wait for the
/// next turn.
pub(super) fn deliver(
    isolate: &mut v8::OwnedIsolate,
    context: &v8::Global<v8::Context>,
    window: &RefCell<WindowCapture>,
) -> bool {
    let count = window.borrow().port_messages.ready.len().min(100);
    if count == 0 {
        return false;
    }
    v8::scope_with_context!(let scope, &mut *isolate, context);
    let source = v8::null(scope).into();
    for _ in 0..count {
        let Some(message) = window.borrow_mut().port_messages.ready.pop_front() else {
            break;
        };
        let port = v8::Local::new(scope, &message.port).into();
        message.content.deliver(scope, "", source, port);
    }
    true
}
