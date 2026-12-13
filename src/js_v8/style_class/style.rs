use crate::css::parse_style_text;
use crate::dom::{Node, NodePtr};
use crate::js_v8::custom_elements::CeReactionsGuard;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::templates::{self, TemplateKind};
use crate::js_v8::tree::mutation::{self, DomMutation};
use std::collections::BTreeMap;
use std::rc::Rc;

pub(crate) struct StyleData {
    pub(crate) node: NodePtr,
    pub(crate) registry: Rc<NodeRegistry>,
}

pub(crate) fn build_style_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    registry: &NodeRegistry,
    node_id: u32,
) -> v8::Local<'s, v8::Object> {
    let template = templates::cached(scope, registry, TemplateKind::Style, |scope, template| {
        install_method(scope, template, "getPropertyValue", get_property_value);
        install_method(scope, template, "setProperty", set_property);
        install_method(scope, template, "removeProperty", remove_property);
        install_method(scope, template, "item", item);
        install_accessor(scope, template, "cssText", get_css_text, set_css_text);
        // Every property Stylo exposes (`position`, `zIndex`, `cssFloat`,
        // `webkitTransform`, `margin-top`, ...) reads and writes the element's
        // style attribute. NON_MASKING keeps methods and expandos reachable.
        template.set_named_property_handler(
            v8::NamedPropertyHandlerConfiguration::new()
                .getter(named_getter)
                .setter(named_setter)
                .query(named_query)
                .flags(
                    v8::PropertyHandlerFlags::NON_MASKING
                        | v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS,
                ),
        );
    });
    templates::instantiate_style(scope, template, node_id)
}

fn read_style_map(node: &NodePtr) -> BTreeMap<String, String> {
    match &*node.borrow() {
        Node::Element(el) => el
            .attributes
            .get("style")
            .map(|css| parse_style_text(css))
            .unwrap_or_default(),
        _ => BTreeMap::new(),
    }
}

fn has_style_attribute(node: &NodePtr) -> bool {
    matches!(&*node.borrow(), Node::Element(el) if el.attributes.contains_key("style"))
}

/// Writes `style` back as the element's style attribute. Every CSSOM setter is
/// `[CEReactions]`: an observed `style` attribute's `attributeChangedCallback`
/// runs before the setter returns, not later with stale old/new values.
fn commit_style_map(
    scope: &mut v8::PinScope<'_, '_>,
    style_data: &StyleData,
    style: &BTreeMap<String, String>,
) {
    let _reactions = CeReactionsGuard::new(scope, &style_data.registry);
    let css = serialize_style(style);
    if css.is_empty() {
        if has_style_attribute(&style_data.node) {
            mutation::apply_dom_mutation(
                &style_data.registry,
                DomMutation::RemoveAttribute {
                    node: &style_data.node,
                    name: "style",
                },
            );
        }
    } else {
        mutation::apply_dom_mutation(
            &style_data.registry,
            DomMutation::SetAttribute {
                node: &style_data.node,
                name: "style",
                value: &css,
            },
        );
    }
}

fn this_style(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<StyleData> {
    templates::style_receiver(scope, args.this())
}

fn holder_style(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::PropertyCallbackArguments,
) -> Option<StyleData> {
    templates::style_receiver(scope, args.holder())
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

fn install_accessor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<v8::ObjectTemplate>,
    name: &str,
    getter: impl v8::MapFnTo<v8::AccessorNameGetterCallback>,
    setter: impl v8::MapFnTo<v8::AccessorNameSetterCallback>,
) {
    let name_str = v8_str(scope, name);
    template.set_accessor_with_configuration(
        name_str.into(),
        v8::AccessorConfiguration::new(getter).setter(setter),
    );
}

fn get_property_value(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let k = args.get(0).to_rust_string_lossy(scope);
    let Some(style_data) = this_style(scope, &args) else {
        return;
    };

    let style = read_style_map(&style_data.node);
    let val = style.get(&k).cloned().unwrap_or_default();
    let s = v8_str(scope, &val);
    retval.set(s.into());
}

fn set_property(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let k = args.get(0).to_rust_string_lossy(scope);
    let v = args.get(1).to_rust_string_lossy(scope);
    let Some(style_data) = this_style(scope, &args) else {
        return;
    };

    let mut style = read_style_map(&style_data.node);
    let mutated = if v.is_empty() {
        style.remove(&k).is_some()
    } else {
        style.insert(k, v);
        true
    };
    if mutated {
        commit_style_map(scope, &style_data, &style);
    }
}

fn remove_property(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let k = args.get(0).to_rust_string_lossy(scope);
    let Some(style_data) = this_style(scope, &args) else {
        return;
    };

    let mut style = read_style_map(&style_data.node);
    let old = style.remove(&k);
    if old.is_some() {
        commit_style_map(scope, &style_data, &style);
    }
    let s = v8_str(scope, old.as_deref().unwrap_or(""));
    retval.set(s.into());
}

fn item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let idx = args.get(0).uint32_value(scope).unwrap_or(0) as usize;
    let Some(style_data) = this_style(scope, &args) else {
        return;
    };

    let style = read_style_map(&style_data.node);
    if let Some(k) = style.keys().nth(idx) {
        let s = v8_str(scope, k);
        retval.set(s.into());
    } else {
        let empty = v8_str(scope, "");
        retval.set(empty.into());
    }
}

fn get_css_text(
    scope: &mut v8::PinScope<'_, '_>,
    _name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(style_data) = holder_style(scope, &args) else {
        return;
    };

    let style = read_style_map(&style_data.node);
    let css = serialize_style(&style);
    let s = v8_str(scope, &css);
    retval.set(s.into());
}

fn set_css_text(
    scope: &mut v8::PinScope<'_, '_>,
    _name: v8::Local<v8::Name>,
    value: v8::Local<v8::Value>,
    args: v8::PropertyCallbackArguments,
    _retval: v8::ReturnValue<()>,
) {
    let Some(style_data) = holder_style(scope, &args) else {
        return;
    };

    let css = value.to_rust_string_lossy(scope);
    let style = parse_style_text(&css);
    commit_style_map(scope, &style_data, &style);
}

fn serialize_style(style: &BTreeMap<String, String>) -> String {
    style
        .iter()
        .map(|(key, value)| format!("{key}: {value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

fn resolve_named_property(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: &v8::PropertyCallbackArguments,
) -> Option<(StyleData, String)> {
    let style_data = templates::style_handle(scope, args.holder())?;
    let js_name = name.to_rust_string_lossy(scope);
    let css_name = super::exposed_css_property(&js_name)?;
    Some((style_data, css_name))
}

fn named_getter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some((style_data, css_name)) = resolve_named_property(scope, name, &args) else {
        return v8::Intercepted::kNo;
    };
    let style = read_style_map(&style_data.node);
    let val = style.get(&css_name).map(String::as_str).unwrap_or_default();
    retval.set(v8_str(scope, val).into());
    v8::Intercepted::kYes
}

fn named_setter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    value: v8::Local<v8::Value>,
    args: v8::PropertyCallbackArguments,
    _retval: v8::ReturnValue<()>,
) -> v8::Intercepted {
    let Some((style_data, css_name)) = resolve_named_property(scope, name, &args) else {
        return v8::Intercepted::kNo;
    };
    // CSSOM attributes are [LegacyNullToEmptyString]: null clears the property.
    let val = if value.is_null() {
        String::new()
    } else {
        value.to_rust_string_lossy(scope)
    };
    let mut style = read_style_map(&style_data.node);
    let mutated = if val.is_empty() {
        style.remove(&css_name).is_some()
    } else {
        style.insert(css_name, val);
        true
    };
    if mutated {
        commit_style_map(scope, &style_data, &style);
    }
    v8::Intercepted::kYes
}

fn named_query(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    if resolve_named_property(scope, name, &args).is_none() {
        return v8::Intercepted::kNo;
    }
    retval.set(v8::Integer::new(scope, 0));
    v8::Intercepted::kYes
}
