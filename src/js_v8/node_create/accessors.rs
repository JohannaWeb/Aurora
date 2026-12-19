use crate::dom::{Node, ShadowTreeBackend};
use crate::js_v8::custom_elements::CeReactionsGuard;
use crate::js_v8::style_class::classlist;
use crate::js_v8::tree::mutation;

use super::create_js_node;
use super::identity::{this_node, v8_str};

pub(super) fn get_hidden(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let hidden = matches!(&*node_data.node.borrow(), Node::Element(el) if el.attributes.contains_key("hidden"));
    retval.set(v8::Boolean::new(scope, hidden).into());
}

pub(super) fn set_hidden(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let value = args.get(0);
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);
    let mutation = if value.boolean_value(scope) {
        mutation::DomMutation::SetAttribute {
            node: &node_data.node,
            name: "hidden",
            value: "",
        }
    } else {
        mutation::DomMutation::RemoveAttribute {
            node: &node_data.node,
            name: "hidden",
        }
    };
    let _mutation_result = mutation::apply_dom_mutation(&node_data.registry, mutation);
}

/// `ShadowRoot.host` — for a synthetic shadow-root fragment, the host element it is
/// attached to. Returns `undefined` for any node that is not a shadow root, so it is a
/// harmless absent property on normal nodes.
pub(super) fn get_shadow_host(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };

    if let Some(host) = crate::dom::SyntheticShadowTreeBackend.host_for_shadow_root(&node_data.node)
    {
        let js_node = create_js_node(scope, host, &node_data.registry, &node_data.document);
        retval.set(js_node.into());
    } else {
        retval.set(v8::undefined(scope).into());
    }
}

pub(super) fn get_text_content(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };

    let text = mutation::collect_text(&node_data.node);
    retval.set(v8_str(scope, &text).into());
}

pub(super) fn set_text_content(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let value = args.get(0);
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);

    let text = value.to_rust_string_lossy(scope);
    let _mutation_result = mutation::apply_dom_mutation(
        &node_data.registry,
        mutation::DomMutation::SetTextContent {
            node: &node_data.node,
            text,
        },
    );
    node_data.registry.mark_layout_dirty(&node_data.node);
}

pub(super) fn get_outer_html(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };

    let html = crate::dom::serialize_outer_html(&node_data.node);
    retval.set(v8_str(scope, &html).into());
}

pub(super) fn get_classlist(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let obj = classlist::build_classlist_object(scope, &node_data);
    retval.set(obj.into());
}

/// <https://html.spec.whatwg.org/multipage/iframe-embed-object.html#dom-iframe-sandbox>
pub(super) fn get_sandbox(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let obj = classlist::build_token_list(scope, &node_data, "sandbox");
    retval.set(obj.into());
}

/// `[PutForwards=value]`: assigning to `sandbox` sets the attribute.
pub(super) fn set_sandbox(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let value = args.get(0).to_rust_string_lossy(scope);
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);
    let mutation = mutation::DomMutation::SetAttribute {
        node: &node_data.node,
        name: "sandbox",
        value: &value,
    };
    let _mutation_result = mutation::apply_dom_mutation(&node_data.registry, mutation);
}
