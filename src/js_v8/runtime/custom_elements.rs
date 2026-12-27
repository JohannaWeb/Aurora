use crate::dom::Node;
use crate::js_v8::custom_elements::CeRegistry;

use super::super::dom_exception::throw_dom_exception;
use super::super::dom_impl::descendant_elements;
use super::super::node_create::create_js_node;
use super::{ctx_registry, ctx_registry_and_document, v8_str};

/// Read a lifecycle callback (`connectedCallback`, …) off a constructor's
/// prototype, returning a global handle if it's a function.
fn read_proto_callback(
    scope: &mut v8::PinScope<'_, '_>,
    proto: v8::Local<'_, v8::Object>,
    name: &str,
) -> Option<Option<v8::Global<v8::Function>>> {
    let val = proto.get(scope, v8_str(scope, name).into())?;
    if val.is_undefined() {
        return Some(None);
    }
    let Ok(func) = v8::Local::<v8::Function>::try_from(val) else {
        super::ce_interface::type_error(scope, "Expected a lifecycle callback");
        return None;
    };
    Some(Some(v8::Global::new(scope, func)))
}

/// Internal registration without the compatibility upgrade hook.
pub(super) fn ce_define_native(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if let Some(registry) = ctx_registry(scope) {
        register(scope, &registry.ce_registry, &args);
    }
}

pub(super) fn register(
    scope: &mut v8::PinScope<'_, '_>,
    ce: &CeRegistry,
    args: &v8::FunctionCallbackArguments,
) -> Option<String> {
    let name = args.get(0).to_string(scope)?.to_rust_string_lossy(scope);
    let ctor_val = args.get(1);
    let Ok(func) = v8::Local::<v8::Function>::try_from(ctor_val) else {
        super::ce_interface::type_error(scope, "Expected a custom element constructor");
        return None;
    };
    let ctor_obj: v8::Local<v8::Object> = func.into();
    let constructor = v8::Global::new(scope, func);
    if ce.definition_is_running() {
        throw_dom_exception(
            scope,
            "NotSupportedError",
            "A definition is already running",
        );
        return None;
    }
    if let Err(error) = ce.validate_define(scope, &name, &constructor) {
        throw_dom_exception(scope, error.exception_name(), &error.message(&name));
        return None;
    }

    ce.set_definition_is_running(true);
    let definition = read_definition(scope, ce, name.clone(), ctor_obj, constructor);
    ce.set_definition_is_running(false);
    ce.define(definition?);
    if let Some(resolver) = ce.take_when_defined(&name) {
        let resolver = v8::Local::new(scope, resolver);
        resolver.resolve(scope, ctor_val);
    }
    Some(name)
}

fn read_definition(
    scope: &mut v8::PinScope<'_, '_>,
    ce: &CeRegistry,
    name: String,
    ctor_obj: v8::Local<v8::Object>,
    constructor: v8::Global<v8::Function>,
) -> Option<super::super::custom_elements::CeDefinition> {
    let proto = ctor_obj.get(scope, v8_str(scope, "prototype").into())?;
    let Ok(proto) = v8::Local::<v8::Object>::try_from(proto) else {
        super::ce_interface::type_error(scope, "Expected an object prototype");
        return None;
    };
    let connected = read_proto_callback(scope, proto, "connectedCallback")?;
    let disconnected = read_proto_callback(scope, proto, "disconnectedCallback")?;
    let adopted = read_proto_callback(scope, proto, "adoptedCallback")?;
    let attribute_changed = read_proto_callback(scope, proto, "attributeChangedCallback")?;
    let mut observed_attributes = std::collections::HashSet::new();
    if attribute_changed.is_some() {
        let observed = ctor_obj.get(scope, v8_str(scope, "observedAttributes").into())?;
        if let Ok(arr) = v8::Local::<v8::Array>::try_from(observed) {
            for i in 0..arr.length() {
                let item = arr.get_index(scope, i)?.to_string(scope)?;
                observed_attributes.insert(item.to_rust_string_lossy(scope));
            }
        }
    }

    let form_associated = ctor_obj
        .get(scope, v8_str(scope, "formAssociated").into())?
        .is_true();
    let form_associated_callback = read_proto_callback(scope, proto, "formAssociatedCallback")?;
    let form_disabled_callback = read_proto_callback(scope, proto, "formDisabledCallback")?;
    let form_reset_callback = read_proto_callback(scope, proto, "formResetCallback")?;
    let form_state_restore_callback =
        read_proto_callback(scope, proto, "formStateRestoreCallback")?;

    Some(super::super::custom_elements::CeDefinition {
        name,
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
    })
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

    let mut candidates = Vec::new();
    descendant_elements(&root, &mut candidates);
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
