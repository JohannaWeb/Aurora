mod callbacks;

use std::rc::Rc;

use crate::blitz_document::ComputedPseudo;
use crate::dom::{Node, NodePtr};
use crate::js_v8::dom_exception::throw_dom_exception;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::templates::{self, TemplateKind};

/// Cycle-free target stored inside `NodeRegistry` for a `getComputedStyle` call.
#[derive(Clone)]
pub(crate) struct ComputedStyleTarget {
    pub(crate) node: NodePtr,
    pub(crate) pseudo: Option<ComputedPseudo>,
    pub(crate) valid_pseudo: bool,
}

/// Checked handle resolved from a computed style receiver against the current
/// context's `NodeRegistry`.
pub(crate) struct ComputedStyleData {
    pub(crate) target: ComputedStyleTarget,
    pub(crate) registry: Rc<NodeRegistry>,
}

/// `window.getComputedStyle(elt, pseudoElt?)`: returns a live read-only
/// `CSSStyleDeclaration` backed by Stylo computed values and Blitz layout.
pub(crate) fn get_computed_style(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };

    let elt_val = args.get(0);
    let Some(elt_obj) = elt_val.to_object(scope) else {
        throw_element_type_error(scope);
        return;
    };
    let Some(node_data) = templates::node_handle(scope, elt_obj) else {
        throw_element_type_error(scope);
        return;
    };
    if !matches!(&*node_data.node.borrow(), Node::Element(_)) {
        throw_element_type_error(scope);
        return;
    }

    let pseudo_arg = args.get(1);
    let (pseudo, valid_pseudo) = if pseudo_arg.is_undefined() || pseudo_arg.is_null() {
        (None, true)
    } else {
        let raw = pseudo_arg.to_rust_string_lossy(scope);
        parse_pseudo_arg(&raw)
    };

    let target_id = registry.register_computed_style_target(&node_data.node, pseudo, valid_pseudo);
    let template = templates::cached(
        scope,
        &registry,
        TemplateKind::ComputedStyle,
        |scope, template| {
            install_method(
                scope,
                template,
                "getPropertyValue",
                callbacks::get_property_value,
            );
            install_method(
                scope,
                template,
                "getPropertyPriority",
                callbacks::get_property_priority,
            );
            install_method(
                scope,
                template,
                "setProperty",
                callbacks::set_readonly_error,
            );
            install_method(
                scope,
                template,
                "removeProperty",
                callbacks::set_readonly_error,
            );
            install_method(scope, template, "item", callbacks::item);
            install_readonly_accessor(scope, template, "length", callbacks::get_length);
            install_rw_accessor(
                scope,
                template,
                "cssText",
                callbacks::get_css_text,
                callbacks::set_css_text,
            );
            install_readonly_accessor(scope, template, "parentRule", callbacks::get_parent_rule);
            template.set_named_property_handler(
                v8::NamedPropertyHandlerConfiguration::new()
                    .getter(callbacks::named_getter)
                    .setter(callbacks::named_setter)
                    .query(callbacks::named_query)
                    .enumerator(callbacks::named_enumerator)
                    .flags(
                        v8::PropertyHandlerFlags::NON_MASKING
                            | v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS,
                    ),
            );
            template.set_indexed_property_handler(
                v8::IndexedPropertyHandlerConfiguration::new()
                    .getter(callbacks::indexed_getter)
                    .query(callbacks::indexed_query)
                    .enumerator(callbacks::indexed_enumerator)
                    .flags(v8::PropertyHandlerFlags::NON_MASKING),
            );
        },
    );

    let obj = templates::instantiate_computed_style(scope, template, target_id);
    if let Some(proto) = computed_style_prototype(scope) {
        let _ = obj.set_prototype(scope, proto.into());
    }
    retval.set(obj.into());
}

fn parse_pseudo_arg(raw: &str) -> (Option<ComputedPseudo>, bool) {
    if raw.is_empty() {
        (None, true)
    } else if raw.eq_ignore_ascii_case("::before") || raw.eq_ignore_ascii_case(":before") {
        (Some(ComputedPseudo::Before), true)
    } else if raw.eq_ignore_ascii_case("::after") || raw.eq_ignore_ascii_case(":after") {
        (Some(ComputedPseudo::After), true)
    } else {
        (None, false)
    }
}

fn computed_style_prototype<'s>(
    scope: &mut v8::PinScope<'s, '_>,
) -> Option<v8::Local<'s, v8::Object>> {
    let global = scope.get_current_context().global(scope);
    let ctor_key = v8_str(scope, "CSSStyleDeclaration");
    let ctor = global.get(scope, ctor_key.into())?.to_object(scope)?;
    let proto_key = v8_str(scope, "prototype");
    ctor.get(scope, proto_key.into())?.to_object(scope)
}

fn throw_element_type_error(scope: &mut v8::PinScope<'_, '_>) {
    let message = v8_str(
        scope,
        "Failed to execute 'getComputedStyle' on 'Window': parameter 1 is not of type 'Element'.",
    );
    let err = v8::Exception::type_error(scope, message);
    scope.throw_exception(err);
}

fn throw_readonly_error(scope: &mut v8::PinScope<'_, '_>) {
    throw_dom_exception(
        scope,
        "NoModificationAllowedError",
        "These styles are computed, and therefore read-only.",
    );
}

fn this_computed(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<ComputedStyleData> {
    templates::computed_style_receiver(scope, args.this())
}

fn holder_computed(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::PropertyCallbackArguments,
) -> Option<ComputedStyleData> {
    templates::computed_style_receiver(scope, args.holder())
}

fn read_computed_property(data: &ComputedStyleData, property: &str) -> String {
    if !data.target.valid_pseudo {
        return String::new();
    }
    data.registry
        .computed_style_property(&data.target.node, data.target.pseudo, property)
        .unwrap_or_default()
}

fn read_computed_names(data: &ComputedStyleData) -> Vec<String> {
    if !data.target.valid_pseudo {
        return Vec::new();
    }
    data.registry
        .computed_style_property_names(&data.target.node, data.target.pseudo)
}

/// Converts a JS CSSStyleDeclaration property name (`marginBottom`, `cssFloat`,
/// `webkitTransform`, `MozTransform`, `margin-bottom`) to its CSS name.
fn js_name_to_css_name(js_name: &str) -> Option<String> {
    if js_name == "cssFloat" {
        return Some("float".to_string());
    }
    if js_name.is_empty() || js_name.starts_with("--") {
        return None;
    }
    if !js_name.bytes().any(|b| b.is_ascii_uppercase()) {
        return Some(js_name.to_string());
    }
    let mut out = String::with_capacity(js_name.len() + 4);
    let bytes = js_name.as_bytes();
    // Vendor-prefixed camelCase properties (`webkit...`, `moz...`, `ms...`,
    // `Moz...`, `Webkit...`) carry a leading hyphen in CSSOM.
    if js_name.starts_with("webkit")
        || js_name.starts_with("moz")
        || js_name.starts_with("ms")
        || matches!(bytes.first(), Some(b'A'..=b'Z'))
    {
        out.push('-');
    }
    for &b in bytes {
        if b.is_ascii_uppercase() {
            out.push('-');
            out.push(b.to_ascii_lowercase() as char);
        } else {
            out.push(b as char);
        }
    }
    // Avoid doubling leading '-' if `WebkitTransform` started uppercase.
    if out.starts_with("--") {
        out.remove(0);
    }
    Some(out)
}

fn install_method<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<v8::ObjectTemplate>,
    name: &str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let t = v8::FunctionTemplate::builder(callback).build(scope);
    let name_str = v8_str(scope, name);
    template.set(name_str.into(), t.into());
}

fn install_readonly_accessor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<v8::ObjectTemplate>,
    name: &str,
    getter: impl v8::MapFnTo<v8::AccessorNameGetterCallback>,
) {
    template.set_accessor_with_configuration(
        v8_str(scope, name).into(),
        v8::AccessorConfiguration::new(getter),
    );
}

fn install_rw_accessor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<v8::ObjectTemplate>,
    name: &str,
    getter: impl v8::MapFnTo<v8::AccessorNameGetterCallback>,
    setter: impl v8::MapFnTo<v8::AccessorNameSetterCallback>,
) {
    template.set_accessor_with_configuration(
        v8_str(scope, name).into(),
        v8::AccessorConfiguration::new(getter).setter(setter),
    );
}
