use crate::dom::Node;

use super::super::dom_exception::throw_dom_exception;
use super::super::node_create::create_js_node;
use super::super::selectors::query;
use super::{ctx_registry, ctx_registry_and_document, v8_str};

/// Read a lifecycle callback (`connectedCallback`, …) off a constructor's
/// prototype, returning a global handle if it's a function.
fn read_proto_callback(
    scope: &mut v8::PinScope<'_, '_>,
    proto: v8::Local<'_, v8::Object>,
    name: &str,
) -> Option<v8::Global<v8::Function>> {
    let key = v8_str(scope, name);
    let val = proto.get(scope, key.into())?;
    if val.is_function() {
        let func = v8::Local::<v8::Function>::try_from(val).ok()?;
        Some(v8::Global::new(scope, func))
    } else {
        None
    }
}

/// `__aurora_ce_define_native(name, ctor)` — mirror a `customElements.define`
/// call into the native registry (Phase 1). Reads the constructor's
/// `observedAttributes` and prototype lifecycle callbacks once, at definition
/// time, the way Ladybird's `CustomElementDefinition` captures them.
pub(super) fn ce_define_native(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let ctor_val = args.get(1);
    if name.is_empty() || !ctor_val.is_function() {
        return;
    }
    let ctor_obj = match v8::Local::<v8::Object>::try_from(ctor_val) {
        Ok(obj) => obj,
        Err(_) => return,
    };
    let constructor = match v8::Local::<v8::Function>::try_from(ctor_val) {
        Ok(func) => v8::Global::new(scope, func),
        Err(_) => return,
    };

    // observedAttributes: a static array on the constructor.
    let mut observed_attributes = std::collections::HashSet::new();
    let observed_key = v8_str(scope, "observedAttributes");
    if let Some(observed_val) = ctor_obj.get(scope, observed_key.into())
        && observed_val.is_array()
        && let Ok(arr) = v8::Local::<v8::Array>::try_from(observed_val)
    {
        for i in 0..arr.length() {
            if let Some(item) = arr.get_index(scope, i) {
                observed_attributes.insert(item.to_rust_string_lossy(scope));
            }
        }
    }

    // Lifecycle callbacks live on the constructor's prototype.
    let proto_key = v8_str(scope, "prototype");
    let proto = ctor_obj
        .get(scope, proto_key.into())
        .and_then(|p| v8::Local::<v8::Object>::try_from(p).ok());
    let (
        connected,
        disconnected,
        adopted,
        attribute_changed,
        form_associated_callback,
        form_disabled_callback,
        form_reset_callback,
        form_state_restore_callback,
    ) = match proto {
        Some(proto) => (
            read_proto_callback(scope, proto, "connectedCallback"),
            read_proto_callback(scope, proto, "disconnectedCallback"),
            read_proto_callback(scope, proto, "adoptedCallback"),
            read_proto_callback(scope, proto, "attributeChangedCallback"),
            read_proto_callback(scope, proto, "formAssociatedCallback"),
            read_proto_callback(scope, proto, "formDisabledCallback"),
            read_proto_callback(scope, proto, "formResetCallback"),
            read_proto_callback(scope, proto, "formStateRestoreCallback"),
        ),
        None => (None, None, None, None, None, None, None, None),
    };

    let form_associated = ctor_obj
        .get(scope, v8_str(scope, "formAssociated").into())
        .is_some_and(|v| v.is_true());

    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    let ce = &registry.ce_registry;

    if ce.definition_is_running() {
        throw_dom_exception(
            scope,
            "NotSupportedError",
            "customElements.define was re-entered from a constructor",
        );
        return;
    }
    if let Err(error) = ce.validate_define(scope, &name, &constructor) {
        throw_dom_exception(scope, error.exception_name(), &error.message(&name));
        return;
    }

    ce.set_definition_is_running(true);
    ce.define(super::super::custom_elements::CeDefinition {
        name: name.clone(),
        constructor,
        connected,
        disconnected,
        adopted,
        attribute_changed,
        observed_attributes,
        form_associated,
        form_associated_callback,
        form_disabled_callback,
        form_reset_callback,
        form_state_restore_callback,
        provisional: ce.bootstrap_phase(),
    });
    ce.set_definition_is_running(false);

    // Settle any whenDefined(name) promises now that the name resolves.
    let resolvers = ce.take_when_defined(&name);
    if !resolvers.is_empty() {
        let ctor_value: v8::Local<v8::Value> = ctor_val;
        for resolver in resolvers {
            let resolver = v8::Local::new(scope, resolver);
            resolver.resolve(scope, ctor_value);
        }
    }
}

/// `__aurora_ce_get_native(name)` — the registered constructor for a name, or
/// `undefined`. Backs `customElements.get`.
pub(super) fn ce_get_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    match registry.ce_registry.lookup(&name) {
        Some(definition) => {
            let ctor = v8::Local::new(scope, &definition.constructor);
            retval.set(ctor.into());
        }
        None => retval.set(v8::undefined(scope).into()),
    }
}

/// `__aurora_ce_when_defined_native(name)` — a promise that settles when the
/// name is defined. Resolves immediately if it already is; rejects with a
/// SyntaxError for an invalid name, per spec.
pub(super) fn ce_when_defined_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return;
    };
    let promise = resolver.get_promise(scope);
    retval.set(promise.into());

    if !super::super::custom_elements::is_valid_custom_element_name(&name) {
        if let Some(error) = super::super::dom_exception::create(
            scope,
            "SyntaxError",
            "not a valid custom element name",
        ) {
            resolver.reject(scope, error);
        }
        return;
    }
    match registry.ce_registry.lookup(&name) {
        Some(definition) => {
            let ctor = v8::Local::new(scope, &definition.constructor);
            resolver.resolve(scope, ctor.into());
        }
        None => {
            let global = v8::Global::new(scope, resolver);
            registry.ce_registry.push_when_defined(&name, global);
        }
    }
}

/// `__aurora_ce_construction_stack_top_native()` — the element the running
/// constructor should adopt, or `null` when the constructor was called
/// directly rather than through an upgrade. This is what replaces the JS
/// shim's own `upgradeStack`.
pub(super) fn ce_construction_stack_top_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    _args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    match registry.ce_registry.construction_stack_top() {
        Some(id) => match registry.lookup_js_wrapper(scope, id) {
            Some(wrapper) => retval.set(wrapper.into()),
            None => retval.set(v8::null(scope).into()),
        },
        None => retval.set(v8::null(scope).into()),
    }
}

/// `__aurora_ce_state_native(el)` — the element's custom element state as a
/// string. Backs the `:defined` selector and tests.
pub(super) fn ce_state_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    let state = match super::super::node_create::node_from_js(scope, args.get(0), &registry) {
        Some(node) => {
            let id = registry.register(node.clone());
            let tracked = registry.ce_registry.element_state(id);
            let name = match &*node.borrow() {
                Node::Element(el) => el.tag_name.clone(),
                _ => String::new(),
            };
            if matches!(tracked, super::super::custom_elements::CeState::Undefined)
                && !super::super::custom_elements::is_valid_custom_element_name(&name)
            {
                super::super::custom_elements::CeState::Uncustomized
            } else {
                tracked
            }
        }
        None => super::super::custom_elements::CeState::Undefined,
    };
    let text = match state {
        super::super::custom_elements::CeState::Undefined => "undefined",
        super::super::custom_elements::CeState::Uncustomized => "uncustomized",
        super::super::custom_elements::CeState::Precustomized => "precustomized",
        super::super::custom_elements::CeState::Custom => "custom",
        super::super::custom_elements::CeState::Failed => "failed",
    };
    retval.set(v8_str(scope, text).into());
}

pub(super) fn ce_upgrade_now_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    let attempted = match super::super::node_create::node_from_js(scope, args.get(0), &registry) {
        Some(node) => super::super::custom_elements::upgrade_element_now(scope, &registry, &node),
        None => false,
    };
    retval.set(v8::Boolean::new(scope, attempted).into());
}

/// `__aurora_ce_is_defined_native(name)` — whether a tag name has a native
/// definition. Lets JS and tests consult native registry state.
pub(super) fn ce_is_defined_native(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    let defined = registry.ce_registry.is_defined(&name);
    retval.set(v8::Boolean::new(scope, defined).into());
}

pub(super) fn ce_has_pending_connected_reaction_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = ctx_registry(scope) else {
        return;
    };
    let pending = match super::super::node_create::node_from_js(scope, args.get(0), &registry) {
        Some(node) => {
            let id = registry.register(node);
            registry.ce_registry.has_pending_connected_reaction(id)
        }
        None => false,
    };
    retval.set(v8::Boolean::new(scope, pending).into());
}

pub(super) fn ce_upgrade_candidates_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let Some((registry, document)) = ctx_registry_and_document(scope) else {
        return;
    };
    let Some(root) = super::super::node_create::node_from_js(scope, args.get(0), &registry) else {
        retval.set(v8::Array::new(scope, 0).into());
        return;
    };

    let candidates = query::query_all(&root, "*", &root);
    let include_root = matches!(&*root.borrow(), Node::Element(_));
    let total = candidates.len() + usize::from(include_root);
    let array = v8::Array::new(scope, total as i32);
    let mut index = 0u32;
    if include_root {
        let js_root = create_js_node(scope, root.clone(), &registry, &document);
        array.set_index(scope, index, js_root.into());
        index += 1;
    }
    for node in candidates {
        let js_node = create_js_node(scope, node, &registry, &document);
        array.set_index(scope, index, js_node.into());
        index += 1;
    }
    retval.set(array.into());
}
