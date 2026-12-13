use std::rc::Rc;

use crate::js_v8::form_associated::FormReaction;
use crate::js_v8::registry::NodeRegistry;

use super::registry::Reaction;
use super::upgrades::run_upgrade_constructor;

/// Convert an optional string to a V8 string value, or `null` when absent (or
/// on the rare allocation failure). Used to build `attributeChangedCallback`
/// arguments at drain time.
fn string_or_null<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: &Option<String>,
) -> v8::Local<'s, v8::Value> {
    match value {
        Some(text) => v8::String::new(scope, text)
            .map(|s| s.into())
            .unwrap_or_else(|| v8::null(scope).into()),
        None => v8::null(scope).into(),
    }
}

/// Dynamic `connectedCallback` resolution for controller-extracted custom
/// elements (see [`Reaction::DynamicConnected`]): read the wrapper's
/// `polymerController` property — this may run the lazy getter that creates
/// the controller, which is intended; it is what YouTube's own shell classes
/// do on connect — and invoke its `connectedCallback` with the controller as
/// `this`. Polymer's `connectedCallback` internally enables the data system
/// and calls `ready()` on first flush, so this single call drives template
/// stamping too. A `TryCatch` contains failures so one component's throwing
/// callback cannot poison the remaining reactions in the drain. Returns
/// whether a controller callback was actually invoked; on `false` the caller
/// falls back to the JS trampoline.
fn invoke_controller_connected(
    scope: &mut v8::PinScope<'_, '_>,
    recv: v8::Local<'_, v8::Object>,
) -> bool {
    v8::tc_scope!(let scope, scope);
    let Some(key) = v8::String::new(scope, "polymerController") else {
        return false;
    };
    let Some(ctrl_val) = recv.get(scope, key.into()) else {
        return false;
    };
    let Ok(ctrl) = v8::Local::<v8::Object>::try_from(ctrl_val) else {
        return false;
    };
    if ctrl_val.strict_equals(recv.into()) {
        return false;
    }
    let Some(cb_key) = v8::String::new(scope, "connectedCallback") else {
        return false;
    };
    let Some(cb_val) = ctrl.get(scope, cb_key.into()) else {
        return false;
    };
    let Ok(cb) = v8::Local::<v8::Function>::try_from(cb_val) else {
        return false;
    };
    let _ = cb.call(scope, ctrl.into(), &[]);
    true
}

/// Look up a global function the JS shim installed by name. Used for the
/// shim's orchestration hooks the native reaction/upgrade path calls into
/// (see [`native_connect_trampoline`] and [`after_construct_hook`]). Always
/// present once `custom_elements.js` has run, which happens unconditionally
/// at bootstrap; the `None` case is a defensive fallback for callers of
/// `V8Runtime` that somehow skip bootstrap.
fn global_hook<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
) -> Option<v8::Local<'s, v8::Function>> {
    let context = scope.get_current_context();
    let global = context.global(scope);
    let key = v8::String::new(scope, name).expect("failed to create V8 string");
    global
        .get(scope, key.into())
        .and_then(|v| v8::Local::<v8::Function>::try_from(v).ok())
}

/// `__aurora_ce_native_connect_trampoline__`, the JS shim's orchestration
/// wrapper around `connectedCallback` (see the doc comment on
/// `Reaction::Callback::native_connect`).
fn native_connect_trampoline<'s>(
    scope: &mut v8::PinScope<'s, '_>,
) -> Option<v8::Local<'s, v8::Function>> {
    global_hook(scope, "__aurora_ce_native_connect_trampoline__")
}

/// `__aurora_ce_after_construct_native__`, the JS shim's orchestration
/// wrapper around the Polymer compensation a construction needs regardless of
/// which side ran it (`ceWrapPropMethods`, `maybeCallCreated`,
/// `readyUpgraded`'s `ready()` dispatch, lifecycle-method preservation — see
/// `afterConstruct` in `custom_elements.js`). Called from
/// [`run_upgrade_constructor`] once a construction succeeds, whether native
/// actually ran the constructor or the shim got there first.
pub(super) fn after_construct_hook<'s>(
    scope: &mut v8::PinScope<'s, '_>,
) -> Option<v8::Local<'s, v8::Function>> {
    global_hook(scope, "__aurora_ce_after_construct_native__")
}

/// Invoke a single reaction against `recv` (the element's JS wrapper). Shared
/// by [`super::CeRegistry::invoke_reactions_in_queue`] and — for the reactions an
/// upgrade produces once its constructor has run — [`run_upgrade_constructor`],
/// so both call sites drive `native_connect`/`DynamicConnected` resolution and
/// argument marshalling identically.
pub(super) fn invoke_reaction(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    recv: v8::Local<v8::Object>,
    node_id: u32,
    reaction: Reaction,
) {
    match reaction {
        Reaction::Callback {
            callback,
            args,
            native_connect,
        } => {
            if native_connect && let Some(trampoline) = native_connect_trampoline(scope) {
                let _ = trampoline.call(scope, recv.into(), &[]);
                return;
            }
            let cb = v8::Local::new(scope, callback);
            let arg_locals: Vec<v8::Local<v8::Value>> =
                args.iter().map(|a| v8::Local::new(scope, a)).collect();
            let _ = cb.call(scope, recv.into(), &arg_locals);
        }
        Reaction::Disconnected { callback } => {
            let key =
                v8::String::new(scope, "__ce_connected__").expect("failed to create V8 string");
            let not_connected = v8::Boolean::new(scope, false);
            let _ = recv.set(scope, key.into(), not_connected.into());
            if let Some(callback) = callback {
                let cb = v8::Local::new(scope, callback);
                let _ = cb.call(scope, recv.into(), &[]);
            }
        }
        Reaction::DynamicConnected => {
            // No controller to drive → the element is a classic
            // definition without a prototype connectedCallback
            // (e.g. legacy `attached()` components). Fall back to
            // the JS trampoline: enqueueing this reaction made the
            // shim's connect path defer to us, so the connect MUST
            // be delivered here one way or the other.
            if !invoke_controller_connected(scope, recv)
                && let Some(trampoline) = native_connect_trampoline(scope)
            {
                let _ = trampoline.call(scope, recv.into(), &[]);
            }
        }
        Reaction::AttributeChanged {
            callback,
            name,
            old_value,
            new_value,
        } => {
            let cb = v8::Local::new(scope, callback);
            let name_arg = string_or_null(scope, &Some(name));
            let old_arg = string_or_null(scope, &old_value);
            let new_arg = string_or_null(scope, &new_value);
            let namespace_arg: v8::Local<v8::Value> = v8::null(scope).into();
            let _ = cb.call(
                scope,
                recv.into(),
                &[name_arg, old_arg, new_arg, namespace_arg],
            );
        }
        Reaction::Adopted {
            callback,
            old_document,
            new_document,
        } => {
            let cb = v8::Local::new(scope, callback);
            let old_doc = registry
                .lookup_js_wrapper(scope, old_document)
                .map(|w| w.into())
                .unwrap_or_else(|| v8::null(scope).into());
            let new_doc = registry
                .lookup_js_wrapper(scope, new_document)
                .map(|w| w.into())
                .unwrap_or_else(|| v8::null(scope).into());
            let _ = cb.call(scope, recv.into(), &[old_doc, new_doc]);
        }
        Reaction::Upgrade {
            definition,
            is_connected,
        } => {
            run_upgrade_constructor(scope, registry, node_id, &definition, is_connected);
        }
        Reaction::Form { callback, payload } => {
            let cb = v8::Local::new(scope, callback);
            let args: Vec<v8::Local<v8::Value>> = match payload {
                FormReaction::Associated { form } => {
                    let form = form
                        .and_then(|id| registry.lookup_js_wrapper(scope, id))
                        .map(|wrapper| wrapper.into())
                        .unwrap_or_else(|| v8::null(scope).into());
                    vec![form]
                }
                FormReaction::Disabled { disabled } => {
                    vec![v8::Boolean::new(scope, disabled).into()]
                }
                FormReaction::Reset => Vec::new(),
            };
            let _ = cb.call(scope, recv.into(), &args);
        }
    }
}

/// Invoke queued custom-element reactions (Ladybird's
/// `invoke_custom_element_reactions`). Drains the backup queue element by
/// element, invoking each element's reactions with the element's JS wrapper as
/// the `this` value. Re-checks the queue up to 100 times so reactions enqueued
/// *by* a reaction (e.g. a `connectedCallback` that appends a child) also drain.
pub(in crate::js_v8) fn drain_reactions(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
) -> bool {
    let mut drained_any = false;
    for _ in 0..100 {
        let queue = registry.ce_registry.take_backup_queue();
        if queue.is_empty() {
            break;
        }
        drained_any = true;
        registry
            .ce_registry
            .invoke_reactions_in_queue(scope, registry, queue);
    }
    drained_any
}
