use std::rc::Rc;

use crate::dom::{Node, NodePtr, ShadowTreeBackend};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::selectors::query;
use crate::js_v8::templates;
use crate::js_v8::tree::mutation;

use super::{NodeData, call_global_hook, create_js_node};

pub(in crate::js_v8) fn v8_str<'s>(
    scope: &v8::PinScope<'s, '_, ()>,
    s: &str,
) -> v8::Local<'s, v8::String> {
    // `String::new` only returns `None` past V8's string-length limit or while
    // the isolate is terminating; our callers pass node names and attribute text.
    v8::String::new(scope, s).expect("v8 string allocation failed")
}

/// The node behind a method's receiver (a wrapper, its `classList` or its
/// `attributes`); throws and returns `None` for any other receiver.
pub(in crate::js_v8) fn this_node(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<NodeData> {
    templates::node_receiver(scope, args.this())
}

/// Verify the receiver of a hand-written Web IDL member.
pub(in crate::js_v8) fn this_interface(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
    interface: &str,
) -> Option<NodeData> {
    let data = this_node(scope, args)?;
    if crate::js_v8::bindings::implements(interface_for(&data.node), interface)
        && data
            .registry
            .node_id(&data.node)
            .and_then(|id| data.registry.lookup_js_wrapper(scope, id))
            == Some(args.this())
    {
        return Some(data);
    }
    templates::throw_illegal_invocation(scope);
    None
}

/// The node behind a wrapper accessor's holder; throws if there is none.
pub(super) fn holder_node(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::PropertyCallbackArguments,
) -> Option<NodeData> {
    templates::node_receiver(scope, args.holder())
}

/// The generated interface a wrapper for `node` is an instance of.
pub(in crate::js_v8) fn interface_for(node: &NodePtr) -> &'static str {
    match &*node.borrow() {
        Node::Element(el) if el.tag_name != "#document-fragment" => {
            if matches!(
                el.tag_name.as_str(),
                "svg"
                    | "path"
                    | "g"
                    | "circle"
                    | "rect"
                    | "line"
                    | "polyline"
                    | "polygon"
                    | "ellipse"
                    | "text"
                    | "use"
                    | "defs"
                    | "symbol"
                    | "clipPath"
                    | "linearGradient"
                    | "radialGradient"
                    | "stop"
                    | "mask"
                    | "pattern"
                    | "marker"
                    | "foreignObject"
                    | "feGaussianBlur"
                    | "feOffset"
                    | "feColorMatrix"
            ) {
                "SVGElement"
            } else {
                crate::js_v8::bindings::html_interface(&el.tag_name)
            }
        }
        Node::Element(_) if crate::dom::SyntheticShadowTreeBackend.is_shadow_root(node) => {
            "ShadowRoot"
        }
        Node::Element(_) => "DocumentFragment",
        Node::Text(_) => "Text",
        Node::Comment(_) => "Comment",
        Node::Attr(_) => "Attr",
        Node::Document { .. } => "HTMLDocument",
    }
}

pub(in crate::js_v8) fn node_type(node: &NodePtr) -> i32 {
    match &*node.borrow() {
        Node::Element(el) if el.tag_name == "#document-fragment" => 11,
        Node::Element(_) => 1,
        Node::Attr(_) => 2,
        Node::Text(_) => 3,
        Node::Comment(_) => 8,
        Node::Document { .. } => 9,
    }
}

pub(in crate::js_v8) fn node_name(node: &NodePtr) -> String {
    match &*node.borrow() {
        Node::Element(el) if el.tag_name == "#document-fragment" => {
            "#document-fragment".to_string()
        }
        // The element's tagName: SVG names keep their case.
        Node::Element(el) if interface_for(node) == "SVGElement" => el.tag_name.clone(),
        Node::Element(el) => el.tag_name.to_uppercase(),
        Node::Text(_) => "#text".to_string(),
        Node::Comment(_) => "#comment".to_string(),
        Node::Attr(attr) => attr.attribute().name().to_string(),
        Node::Document { .. } => "#document".to_string(),
    }
}

/// Private (script-invisible) keys on node wrappers.
pub(in crate::js_v8) const NODE_ID: &str = "aurora.nodeId";
pub(in crate::js_v8) const BLITZ_NODE_ID: &str = "aurora.blitzNodeId";
pub(in crate::js_v8) const STYLE: &str = "aurora.style";

/// The private key `name`, the same for every call in the isolate.
pub(in crate::js_v8) fn private_key<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
) -> v8::Local<'s, v8::Private> {
    let name = v8_str(scope, name);
    v8::Private::for_api(scope, Some(name))
}

pub(in crate::js_v8) fn node_from_js(
    scope: &mut v8::PinScope<'_, '_>,
    val: v8::Local<v8::Value>,
    registry: &NodeRegistry,
) -> Option<NodePtr> {
    if !val.is_object() {
        return None;
    }
    let obj = val.to_object(scope)?;
    // Numeric node IDs are local to the wrapper's realm.
    if obj.get_creation_context(scope)? != scope.get_current_context() {
        return None;
    }
    if let Some(id) = templates::node_id(scope, obj) {
        return registry.lookup(id);
    }
    let key = private_key(scope, NODE_ID);
    let id_val = obj.get_private(scope, key)?;
    if id_val.is_int32() {
        let id = id_val.int32_value(scope)? as u32;
        return registry.lookup(id);
    }
    let blitz_key = private_key(scope, BLITZ_NODE_ID);
    let blitz_id_val = obj.get_private(scope, blitz_key)?;
    if !blitz_id_val.is_big_int() {
        return None;
    }
    let blitz_id = blitz_id_val.to_big_int(scope)?.u64_value().0;
    registry.dom_node_for_blitz_id(blitz_dom::NodeId::from_u64(blitz_id))
}

pub(in crate::js_v8) fn is_document_fragment(node: &NodePtr) -> bool {
    matches!(&*node.borrow(), Node::Element(el) if el.tag_name == "#document-fragment")
}

pub(in crate::js_v8) fn track_fragment_children(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    document: &NodePtr,
    children: &[NodePtr],
) {
    for child in children {
        if node_type(child) != 1 || mutation::is_in_template_contents(child) {
            continue;
        }
        let js_node = create_js_node(scope, child.clone(), registry, document);
        call_global_hook(scope, "__aurora_track_custom_element__", js_node);
    }
}

/// The node's parent, or `None` for roots and shadow roots.
pub(in crate::js_v8) fn parent_of(node: &NodePtr) -> Option<NodePtr> {
    // Per DOM semantics DocumentFragment.parentNode and ShadowRoot.parentNode
    // are null. More importantly, do not feed the host back-pointer through
    // `query::find_parent`: a shadow root or template content fragment is
    // intentionally absent from the host's light child list, so that helper
    // would treat the valid pointer as stale and clear it. Connectivity and the
    // `host` accessor use the retained back-pointer directly.
    if is_document_fragment(node) || crate::dom::SyntheticShadowTreeBackend.is_shadow_root(node) {
        return None;
    }
    // The back-pointer is authoritative (see `query::find_parent`): no pointer
    // means no parent. `find_parent` checks the pointer, and rescans under it
    // and repairs it if a move left it stale. Searching other roots cannot
    // find more: a node without a pointer is a miss from every root, and
    // collecting the registry for that cost O(nodes) per `parentNode` read.
    let parent = crate::dom::parent_ptr(node)?;
    query::find_parent(&parent, node)
}

/// The sibling `delta` positions away (negative: before), optionally
/// counting only elements.
pub(in crate::js_v8) fn sibling_of(
    node: &NodePtr,
    delta: i32,
    elements_only: bool,
) -> Option<NodePtr> {
    let parent = crate::dom::parent_ptr(node)?;
    let kids = child_nodes_of(&parent);
    let pos = kids
        .iter()
        .position(|candidate| Rc::ptr_eq(candidate, node))?;
    let step = if delta > 0 { 1 } else { -1 };
    let mut remaining = delta.abs();
    let mut current = pos as i32;

    while remaining > 0 {
        current += step;
        if current < 0 || current >= kids.len() as i32 {
            return None;
        }
        let candidate = &kids[current as usize];
        if !elements_only || node_type(candidate) == 1 {
            remaining -= 1;
            if remaining == 0 {
                return Some(candidate.clone());
            }
        }
    }
    None
}

/// Per spec, `template.innerHTML` reads and writes the template's content
/// fragment, not its light children. Everything else targets the node itself.
pub(in crate::js_v8) fn inner_html_target(node: &NodePtr) -> NodePtr {
    let template_content = match &mut *node.borrow_mut() {
        Node::Element(el) if el.tag_name.eq_ignore_ascii_case("template") => Some(
            el.template_contents
                .get_or_insert_with(|| Node::document_fragment(Vec::new()))
                .clone(),
        ),
        _ => None,
    };
    if let Some(content) = &template_content {
        crate::dom::set_parent(content, node);
    }
    template_content.unwrap_or_else(|| node.clone())
}

pub(in crate::js_v8) fn child_nodes_of(node: &NodePtr) -> Vec<NodePtr> {
    match &*node.borrow() {
        Node::Element(el) => el.children.clone(),
        Node::Document { children, .. } => children.clone(),
        _ => Vec::new(),
    }
}

/// `html` parsed as the contents of `context`.
/// <https://html.spec.whatwg.org/multipage/dynamic-markup-insertion.html#fragment-parsing-algorithm-steps>
pub(in crate::js_v8) fn parsed_html_nodes(context: &NodePtr, html: &str) -> Vec<NodePtr> {
    let host = crate::dom::SyntheticShadowTreeBackend.host_for_shadow_root(context);
    let element = host.as_ref().unwrap_or(context);
    let name = match &*element.borrow() {
        Node::Element(el) if el.tag_name == "#document-fragment" => "template".into(),
        Node::Element(el) => el.tag_name.as_str().into(),
        _ => markup5ever::local_name!("body"),
    };
    let namespace = if crate::js_v8::dom_impl::collected::is_svg(element) {
        markup5ever::ns!(svg)
    } else {
        markup5ever::ns!(html)
    };
    let mut ancestor = Some(element.clone());
    let mut in_form = false;
    while let Some(node) = ancestor.filter(|_| !in_form) {
        in_form = matches!(&*node.borrow(), Node::Element(el) if el.tag_name == "form");
        ancestor = crate::dom::parent_ptr(&node);
    }
    crate::html::Parser::new(html)
        .parse_fragment(markup5ever::QualName::new(None, namespace, name), in_form)
}
