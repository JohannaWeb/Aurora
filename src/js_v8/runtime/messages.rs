//! Window.postMessage and the posted message task queue.
use std::cell::RefCell;

use super::{NodeRegistry, WindowCapture, encoding, message_ports, v8_str};
use crate::js_v8::{dom_exception::throw_dom_exception, internals};

pub(in crate::js_v8) struct PostedMessage {
    content: Content,
    source: v8::Global<v8::Object>,
    origin: String,
    target: TargetOrigin,
}

enum TargetOrigin {
    Any,
    SameOrigin,
    Tuple(url::Origin),
}

pub(super) fn post<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    _: v8::ReturnValue,
) {
    if args.length() == 0 {
        return super::ce_interface::type_error(scope, "postMessage requires a message");
    }
    let Some(target_context) = args.this().get_creation_context(scope) else {
        return;
    };
    if args.this() != target_context.global(scope) {
        return crate::js_v8::templates::throw_illegal_invocation(scope);
    }
    let Some(target_window) = target_context.get_slot::<RefCell<WindowCapture>>() else {
        return;
    };
    #[cfg(not(windows))]
    let source_context = crate::js_v8::v8_ext::incumbent_context(scope);
    #[cfg(windows)]
    let source_context = scope.get_entered_or_microtask_context();
    let Some(source_registry) = source_context.get_slot::<NodeRegistry>() else {
        return;
    };
    let origin = source_registry.origin_url().origin().ascii_serialization();
    let source = v8::Global::new(scope, source_context.global(scope));

    let (origin_arg, transfer) = if let Ok(options) = v8::Local::<v8::Object>::try_from(args.get(1))
    {
        let Some(origin) = options.get(scope, v8_str(scope, "targetOrigin").into()) else {
            return;
        };
        let Some(transfer) = options.get(scope, v8_str(scope, "transfer").into()) else {
            return;
        };
        (origin, transfer)
    } else {
        (args.get(1), args.get(2))
    };
    let target = if origin_arg.is_undefined() {
        TargetOrigin::SameOrigin
    } else {
        let Some(text) = origin_arg.to_string(scope) else {
            return;
        };
        match text.to_rust_string_lossy(scope).as_str() {
            "*" => TargetOrigin::Any,
            "/" => TargetOrigin::SameOrigin,
            url => match url::Url::parse(url) {
                Ok(url) => TargetOrigin::Tuple(url.origin()),
                Err(_) => {
                    throw_dom_exception(scope, "SyntaxError", "Invalid target origin");
                    return;
                }
            },
        }
    };
    let Some(content) = Content::pack(scope, args.get(0), transfer, target_context) else {
        return;
    };
    target_window
        .borrow_mut()
        .messages
        .push_back(PostedMessage {
            content,
            source,
            origin,
            target,
        });
}

/// What a message brings: a copy of its data, and what was moved with it.
pub(super) struct Content {
    parcel: Parcel,
    /// The ports as the receiving window has them.
    ports: Vec<v8::Global<v8::Object>>,
}

impl Content {
    /// Copies `data` for the window `target` and takes what the array
    /// `transfer` lists; `None` with an exception pending.
    pub(super) fn pack<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        data: v8::Local<'s, v8::Value>,
        transfer: v8::Local<'s, v8::Value>,
        target: v8::Local<'s, v8::Context>,
    ) -> Option<Self> {
        let (buffers, ports) = transferables(scope, transfer)?;
        let parcel = Parcel::take(scope, data, buffers, &ports)?;
        let ports = ports
            .into_iter()
            .map(|port| message_ports::move_to(scope, port, target))
            .collect::<Option<_>>()?;
        Some(Self { parcel, ports })
    }

    /// Fires the message at `target`, a port of the current window or, if
    /// `undefined`, the window itself.
    pub(super) fn deliver<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        origin: &str,
        source: v8::Local<'s, v8::Value>,
        target: v8::Local<'s, v8::Value>,
    ) {
        self.parcel.fire(scope, &self.ports, origin, source, target);
    }
}

/// A message without ports, which may go to another thread.
pub(in crate::js_v8) struct Parcel {
    data: Vec<u8>,
    buffers: Buffers,
}

/// What was in buffers that are detached now.
struct Buffers(Vec<v8::SharedRef<v8::BackingStore>>);

// Safety: only the detached buffer had the store, so nothing uses it until a
// buffer on the receiving thread does. V8 counts the references atomically.
unsafe impl Send for Buffers {}

impl Parcel {
    /// Copies `data` for another thread and takes what the array `transfer`
    /// lists; `None` with an exception pending.
    pub(in crate::js_v8) fn pack<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        data: v8::Local<'s, v8::Value>,
        transfer: v8::Local<'s, v8::Value>,
    ) -> Option<Self> {
        let (buffers, ports) = transferables(scope, transfer)?;
        if !ports.is_empty() {
            let message = "A MessagePort can't go to or come from a worker yet";
            throw_dom_exception(scope, "DataCloneError", message);
            return None;
        }
        Self::take(scope, data, buffers, &[])
    }

    /// Copies `data` and takes `buffers`, unless one of those or of `ports` is
    /// gone by then.
    fn take<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        data: v8::Local<'s, v8::Value>,
        buffers: Vec<v8::Local<'s, v8::ArrayBuffer>>,
        ports: &[v8::Local<'s, v8::Object>],
    ) -> Option<Self> {
        let data = encoding::serialize_with_buffers(scope, data, &buffers)?;
        // Serialization invokes getters. They may have detached a buffer or a
        // port, so check the whole list again before detaching anything.
        if buffers.iter().any(|buffer| buffer.was_detached())
            || ports
                .iter()
                .any(|port| !message_ports::can_move(scope, *port))
        {
            let message = "Transfer list contains a detached object";
            throw_dom_exception(scope, "DataCloneError", message);
            return None;
        }
        let stores = buffers.iter().map(|buffer| buffer.get_backing_store());
        let stores = stores.collect();
        for buffer in buffers {
            if buffer.detach(None) != Some(true) {
                return None;
            }
        }
        Some(Self {
            data,
            buffers: Buffers(stores),
        })
    }

    /// Fires the message at `target`: a `Worker` or, if `undefined`, the
    /// global object.
    pub(in crate::js_v8) fn deliver<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        target: v8::Local<'s, v8::Value>,
    ) {
        let source = v8::null(scope).into();
        self.fire(scope, &[], "", source, target);
    }

    fn fire<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        ports: &[v8::Global<v8::Object>],
        origin: &str,
        source: v8::Local<'s, v8::Value>,
        target: v8::Local<'s, v8::Value>,
    ) {
        let Some(hook) = internals::hook(scope, "__aurora_deliver_message__") else {
            return;
        };
        v8::tc_scope!(let scope, scope);
        let data = encoding::deserialize_with_buffers(scope, &self.data, &self.buffers.0);
        let event_type = if data.is_some() {
            "message"
        } else {
            "messageerror"
        };
        if scope.has_caught() {
            scope.reset();
        }
        let ports: Vec<v8::Local<v8::Value>> = ports
            .iter()
            .map(|port| v8::Local::new(scope, port).into())
            .collect();
        let args = [
            v8_str(scope, event_type).into(),
            data.unwrap_or_else(|| v8::null(scope).into()),
            v8_str(scope, origin).into(),
            source,
            v8::Array::new_with_elements(scope, &ports).into(),
            target,
        ];
        let receiver = v8::undefined(scope).into();
        if hook.call(scope, receiver, &args).is_none() {
            log::warn!(target: "aurora::js", "message event: {}", super::exception_message(scope, "threw"));
        }
    }
}

type Transferables<'s> = (
    Vec<v8::Local<'s, v8::ArrayBuffer>>,
    Vec<v8::Local<'s, v8::Object>>,
);

/// The list of what to move in an argument that is either that list itself or
/// a dictionary with it.
pub(in crate::js_v8) fn transfer_list<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    argument: v8::Local<'s, v8::Value>,
) -> Option<v8::Local<'s, v8::Value>> {
    if argument.is_null() {
        return Some(v8::undefined(scope).into());
    }
    match v8::Local::<v8::Object>::try_from(argument) {
        Ok(options) if !argument.is_array() => options.get(scope, v8_str(scope, "transfer").into()),
        _ => Some(argument),
    }
}

/// The buffers and the ports in the array `value`, each of which can be moved.
fn transferables<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Option<Transferables<'s>> {
    let (mut buffers, mut ports) = (Vec::new(), Vec::new());
    if value.is_undefined() {
        return Some((buffers, ports));
    }
    let Ok(values) = v8::Local::<v8::Array>::try_from(value) else {
        super::ce_interface::type_error(scope, "Expected an array of transferables");
        return None;
    };
    for index in 0..values.length() {
        let value = values.get_index(scope, index)?;
        let movable = if let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(value) {
            let fits = buffer.is_detachable() && !buffer.was_detached();
            let fits = fits && !buffers.contains(&buffer);
            buffers.push(buffer);
            fits
        } else if let Some(port) = message_ports::as_port(scope, value) {
            let fits = message_ports::can_move(scope, port) && !ports.contains(&port);
            ports.push(port);
            fits
        } else {
            let message = "Only an ArrayBuffer or a MessagePort can be transferred";
            throw_dom_exception(scope, "DataCloneError", message);
            return None;
        };
        if !movable {
            throw_dom_exception(scope, "DataCloneError", "Invalid or duplicate transferable");
            return None;
        }
    }
    Some((buffers, ports))
}

pub(super) fn deliver(
    isolate: &mut v8::OwnedIsolate,
    context: &v8::Global<v8::Context>,
    window: &RefCell<WindowCapture>,
) -> bool {
    let count = window.borrow().messages.len().min(100);
    if count == 0 {
        return false;
    }
    v8::scope_with_context!(let scope, &mut *isolate, context);
    let context = scope.get_current_context();
    let Some(registry) = context.get_slot::<NodeRegistry>() else {
        return false;
    };
    let window_itself = v8::undefined(scope).into();
    for _ in 0..count {
        let Some(message) = window.borrow_mut().messages.pop_front() else {
            break;
        };
        let source = v8::Local::new(scope, &message.source);
        let matches = match message.target {
            TargetOrigin::Any => true,
            TargetOrigin::Tuple(origin) => origin == registry.origin_url().origin(),
            TargetOrigin::SameOrigin if message.origin == "null" => {
                source.get_creation_context(scope).is_some_and(|sender| {
                    sender.get_security_token(scope) == context.get_security_token(scope)
                })
            }
            TargetOrigin::SameOrigin => {
                message.origin == registry.origin_url().origin().ascii_serialization()
            }
        };
        if matches {
            let (content, origin) = (&message.content, &message.origin);
            content.deliver(scope, origin, source.into(), window_itself);
        }
    }
    true
}
