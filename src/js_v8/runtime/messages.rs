//! Window.postMessage and the posted message task queue.
use std::cell::RefCell;

use super::{NodeRegistry, WindowCapture, encoding, v8_str};
use crate::js_v8::{dom_exception::throw_dom_exception, internals};

pub(in crate::js_v8) struct PostedMessage {
    data: Vec<u8>,
    buffers: Vec<v8::SharedRef<v8::BackingStore>>,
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
    let Some(buffers) = transfer_buffers(scope, transfer) else {
        return;
    };
    let Some(data) = encoding::serialize_with_buffers(scope, args.get(0), &buffers) else {
        return;
    };

    // Serialization invokes getters. It may have detached a buffer as a
    // side effect, so check the whole list again before detaching anything.
    if buffers.iter().any(|buffer| buffer.was_detached()) {
        throw_dom_exception(
            scope,
            "DataCloneError",
            "Transfer list contains a detached buffer",
        );
        return;
    }
    let backing_stores = buffers
        .iter()
        .map(|buffer| buffer.get_backing_store())
        .collect();
    for buffer in buffers {
        if buffer.detach(None) != Some(true) {
            return;
        }
    }
    target_window
        .borrow_mut()
        .messages
        .push_back(PostedMessage {
            data,
            buffers: backing_stores,
            source,
            origin,
            target,
        });
}

fn transfer_buffers<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Option<Vec<v8::Local<'s, v8::ArrayBuffer>>> {
    if value.is_undefined() {
        return Some(Vec::new());
    }
    let Ok(values) = v8::Local::<v8::Array>::try_from(value) else {
        super::ce_interface::type_error(scope, "Expected an array of transferables");
        return None;
    };
    let mut buffers = Vec::new();
    for index in 0..values.length() {
        let value = values.get_index(scope, index)?;
        let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(value) else {
            throw_dom_exception(
                scope,
                "DataCloneError",
                "Only ArrayBuffer transfer is supported",
            );
            return None;
        };
        if !buffer.is_detachable() || buffer.was_detached() || buffers.contains(&buffer) {
            throw_dom_exception(scope, "DataCloneError", "Invalid or duplicate transferable");
            return None;
        }
        buffers.push(buffer);
    }
    Some(buffers)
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
    let global = context.global(scope);
    let Some(registry) = context.get_slot::<NodeRegistry>() else {
        return false;
    };
    let Some(hook) = internals::hook(scope, "__aurora_deliver_message__") else {
        return false;
    };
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
        if !matches {
            continue;
        }
        v8::tc_scope!(let scope, scope);
        let data = encoding::deserialize_with_buffers(scope, &message.data, &message.buffers);
        let event_type = if data.is_some() {
            "message"
        } else {
            "messageerror"
        };
        if scope.has_caught() {
            scope.reset();
        }
        let args = [
            v8_str(scope, event_type).into(),
            data.unwrap_or_else(|| v8::null(scope).into()),
            v8_str(scope, &message.origin).into(),
            source.into(),
        ];
        if hook.call(scope, global.into(), &args).is_none() {
            log::warn!(target: "aurora::js", "message event: {}", super::exception_message(scope, "threw"));
        }
    }
    true
}
