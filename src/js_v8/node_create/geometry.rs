use crate::dom::{Node, NodePtr};

use super::NodeData;
use super::identity::{this_node, v8_str};
use crate::js_v8::registry::NodeRegistry;

/// Build a DOMRect-shaped object from the node's Blitz/Stylo layout (Phase 8.2).
/// Falls back to an all-zero rect when the node isn't laid out (no render
/// document, or a collapsed/unmapped box), matching the previous stub behavior.
fn bounding_rect_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    node_data: &NodeData,
) -> v8::Local<'s, v8::Object> {
    let m = node_data
        .registry
        .client_rect(&node_data.node)
        .unwrap_or_default();
    let obj = v8::Object::new(scope);
    for (key, value) in [
        ("x", m.x),
        ("y", m.y),
        ("left", m.x),
        ("top", m.y),
        ("right", m.x + m.width),
        ("bottom", m.y + m.height),
        ("width", m.width),
        ("height", m.height),
    ] {
        let v = v8::Number::new(scope, value as f64);
        obj.set(scope, v8_str(scope, key).into(), v.into());
    }
    obj
}

pub(super) fn get_bounding_client_rect(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let obj = bounding_rect_object(scope, &node_data);
    retval.set(obj.into());
}

pub(super) fn get_client_rects(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let metrics = node_data.registry.layout_metrics(&node_data.node);
    // A laid-out box exposes its single border-box rect; an unlaid-out node has
    // no client rects.
    match metrics {
        Some(m) if m.width > 0.0 || m.height > 0.0 => {
            let rect = bounding_rect_object(scope, &node_data);
            let array = v8::Array::new(scope, 1);
            array.set_index(scope, 0, rect.into());
            retval.set(array.into());
        }
        _ => retval.set(v8::Array::new(scope, 0).into()),
    }
}

/// Native bridge for ResizeObserver: `[borderWidth, borderHeight,
/// contentWidth, contentHeight, paddingLeft, paddingTop]`, or `undefined`
/// when the element is not rendered.
pub(super) fn get_box_sizes(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    if !node_data.registry.is_rendered(&node_data.node) {
        return;
    }
    let Some(b) = node_data.registry.box_sizes(&node_data.node) else {
        return;
    };
    let values = [
        b.border_box.0,
        b.border_box.1,
        b.content_box.0,
        b.content_box.1,
        b.padding_offset.0,
        b.padding_offset.1,
    ]
    .map(|n| v8::Number::new(scope, f64::from(n)).into());
    retval.set(v8::Array::new_with_elements(scope, &values).into());
}

/// Whether `node` is the document element (`<html>` directly in a document).
fn is_root_element(node: &NodePtr) -> bool {
    let is_html =
        matches!(&*node.borrow(), Node::Element(el) if el.tag_name.eq_ignore_ascii_case("html"));
    is_html
        && crate::dom::parent_ptr(node)
            .is_some_and(|parent| matches!(&*parent.borrow(), Node::Document { .. }))
}

/// The bridge the ResizeObserver polyfill calls on the engine's private
/// object: a layout metric by name, or 0 when the node is not laid out.
pub(super) fn get_layout_metric(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let name = args.get(0).to_rust_string_lossy(scope);
    let value = layout_metric(&node_data.registry, &node_data.node, &name);
    retval.set(v8::Number::new(scope, value).into());
}

/// A box metric of `node` from Blitz/Stylo layout by CSSOM View name, or 0
/// when the node is not laid out. `rendered` is 1 for a rendered node.
pub(in crate::js_v8) fn layout_metric(registry: &NodeRegistry, node: &NodePtr, name: &str) -> f64 {
    // The root element's client size is the viewport, not its box.
    // <https://drafts.csswg.org/cssom-view/#dom-element-clientwidth>
    if matches!(name, "clientWidth" | "clientHeight")
        && is_root_element(node)
        && let Some((width, height)) = registry.viewport_size()
    {
        return f64::from(if name == "clientWidth" { width } else { height });
    }
    // The root element's scroll size is the document's scrolling area.
    // <https://drafts.csswg.org/cssom-view/#dom-element-scrollheight>
    if matches!(name, "scrollWidth" | "scrollHeight")
        && is_root_element(node)
        && let Some((width, height)) = registry.scrolling_area()
    {
        return f64::from(if name == "scrollWidth" { width } else { height });
    }
    if name == "rendered" {
        return f64::from(u8::from(registry.is_rendered(node)));
    }
    let Some(m) = registry.layout_metrics(node) else {
        return 0.0;
    };
    f64::from(match name {
        "offsetWidth" | "clientWidth" | "scrollWidth" => m.width,
        "offsetHeight" | "clientHeight" | "scrollHeight" => m.height,
        "offsetLeft" | "x" | "left" => m.x,
        "offsetTop" | "y" | "top" => m.y,
        _ => 0.0,
    })
}
