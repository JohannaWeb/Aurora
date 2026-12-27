use std::rc::Rc;

use crate::dom::{Node, NodePtr};
use crate::js_v8::bindings::{Error, Fallible};
use crate::js_v8::node_create::{
    call_global_hook, child_nodes_of, create_js_node, is_document_fragment, parent_of,
    track_fragment_children,
};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation;

use super::{Scope, document};

/// The shared steps of insertBefore, appendChild and replaceChild: the
/// hierarchy checks of "ensure pre-insertion validity" (the child checks are
/// not enforced yet), the mutation, then custom-element tracking of the
/// inserted node or, for a fragment, of the children it carried.
pub(super) fn insert<'n>(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    parent: &'n NodePtr,
    node: &'n NodePtr,
    mutation: impl FnOnce(&'n NodePtr, &'n NodePtr) -> mutation::DomMutation<'n>,
) -> Fallible<()> {
    if let Some(message) = mutation::hierarchy_error(parent, node) {
        return Err(Error::Dom {
            name: "HierarchyRequestError",
            message: message.into(),
        });
    }
    let document = document(registry, parent);
    let wrapper = create_js_node(scope, node.clone(), registry, &document);
    let fragment_children = if is_document_fragment(node) {
        child_nodes_of(node)
    } else {
        Vec::new()
    };
    let inherited_template_owner = if is_document_fragment(parent)
        && is_document_fragment(node)
        && crate::dom::parent_ptr(parent).is_none()
    {
        crate::dom::parent_ptr(node).filter(|owner| {
            mutation::is_template_content_link(owner, node)
                && !crate::dom::edit::is_host_including_ancestor(parent, owner)
        })
    } else {
        None
    };
    if let Some(owner) = &inherited_template_owner {
        crate::dom::set_parent(parent, owner);
    }
    mutation::apply_dom_mutation(registry, mutation(parent, node));
    if !mutation::is_in_template_contents(parent) {
        if fragment_children.is_empty() {
            call_global_hook(scope, "__aurora_track_custom_element__", wrapper);
        } else {
            track_fragment_children(scope, registry, &document, &fragment_children);
        }
    }
    registry.mark_layout_dirty(parent);
    crate::js_v8::media_element::run_pending(scope, registry);
    crate::js_v8::script_load::run_inline(scope, registry);
    Ok(())
}

fn text_data(node: &NodePtr) -> Option<String> {
    match &*node.borrow() {
        Node::Text(text) => Some(text.content.clone()),
        _ => None,
    }
}

pub(super) fn normalize_children(registry: &Rc<NodeRegistry>, parent: &NodePtr) {
    let mut run: Option<(NodePtr, String)> = None;
    let mut changed = false;
    for child in child_nodes_of(parent) {
        let Some(data) = text_data(&child) else {
            if let Some((first, joined)) = run.take() {
                changed |= finish_text_run(registry, &first, joined);
            }
            normalize_children(registry, &child);
            continue;
        };
        match &mut run {
            Some((_, joined)) => {
                joined.push_str(&data);
                mutation::apply_dom_mutation(
                    registry,
                    mutation::DomMutation::RemoveChild {
                        parent,
                        child: &child,
                    },
                );
                changed = true;
            }
            None if data.is_empty() => {
                mutation::apply_dom_mutation(
                    registry,
                    mutation::DomMutation::RemoveChild {
                        parent,
                        child: &child,
                    },
                );
                changed = true;
            }
            None => run = Some((child, data)),
        }
    }
    if let Some((first, joined)) = run {
        changed |= finish_text_run(registry, &first, joined);
    }
    if changed {
        registry.mark_layout_dirty(parent);
    }
}

/// Gives a run's first text node the run's joined data, if that changed it.
fn finish_text_run(registry: &Rc<NodeRegistry>, first: &NodePtr, joined: String) -> bool {
    if text_data(first).as_deref() == Some(joined.as_str()) {
        return false;
    }
    mutation::apply_dom_mutation(
        registry,
        mutation::DomMutation::SetTextContent {
            node: first,
            text: joined,
        },
    );
    true
}

/// `node` and its ancestors, root first.
pub(super) fn ancestors_from_root(node: &NodePtr) -> Vec<NodePtr> {
    let mut chain = vec![node.clone()];
    while let Some(parent) = parent_of(chain.last().unwrap()) {
        chain.push(parent);
    }
    chain.reverse();
    chain
}

/// DOM's "equals" (<https://dom.spec.whatwg.org/#concept-node-equals>).
/// Elements compare by tag name and attribute set (Aurora keeps no separate
/// namespace or prefix), character data by data, and every node by its
/// children in order. Template contents and shadow roots are not children.
pub(super) fn nodes_equal(a: &NodePtr, b: &NodePtr) -> bool {
    if Rc::ptr_eq(a, b) {
        return true;
    }
    let same = match (&*a.borrow(), &*b.borrow()) {
        (Node::Element(x), Node::Element(y)) => {
            x.tag_name == y.tag_name && x.attributes == y.attributes
        }
        (Node::Text(x), Node::Text(y)) | (Node::Comment(x), Node::Comment(y)) => {
            x.content == y.content
        }
        (Node::Attr(x), Node::Attr(y)) => x.attribute() == y.attribute(),
        (Node::Document { .. }, Node::Document { .. }) => true,
        _ => false,
    };
    if !same {
        return false;
    }
    let (left, right) = (child_nodes_of(a), child_nodes_of(b));
    left.len() == right.len() && left.iter().zip(&right).all(|(x, y)| nodes_equal(x, y))
}
