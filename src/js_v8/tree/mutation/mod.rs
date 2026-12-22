use super::*;
use crate::dom::Attribute;
use crate::js_v8::registry::NodeRegistry;
use std::rc::Rc;

mod apply;
mod attributes;
#[cfg(test)]
mod dom_defects_tests;
mod mirror;
mod reactions;
#[cfg(test)]
mod tests;
mod tree_ops;

pub(crate) use apply::apply_dom_mutation;
#[allow(unused_imports)]
pub(crate) use tree_ops::{
    append_child_ptr, clone_node, collect_text, contains_ptr, insert_before_ptr, is_connected_to,
    is_in_template_contents, is_template_content_link, prepend_child_ptr, remove_child_ptr,
    replace_child_ptr, set_text_content,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DomMutationKind {
    AppendChild,
    PrependChild,
    InsertBefore,
    RemoveChild,
    ReplaceChild,
    SetAttribute,
    RemoveAttribute,
    SetTextContent,
    ReplaceChildren,
    AttachShadow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DomMutationResult {
    pub(crate) kind: DomMutationKind,
    pub(crate) render_synced: bool,
    pub(crate) target_id: u32,
    pub(crate) changed: bool,
}

pub(crate) enum DomMutation<'a> {
    AppendChild {
        parent: &'a NodePtr,
        child: &'a NodePtr,
    },
    PrependChild {
        parent: &'a NodePtr,
        child: &'a NodePtr,
    },
    InsertBefore {
        parent: &'a NodePtr,
        new_child: &'a NodePtr,
        ref_child: Option<&'a NodePtr>,
    },
    RemoveChild {
        parent: &'a NodePtr,
        child: &'a NodePtr,
    },
    ReplaceChild {
        parent: &'a NodePtr,
        new_child: &'a NodePtr,
        old_child: &'a NodePtr,
    },
    SetAttribute {
        node: &'a NodePtr,
        name: &'a str,
        value: &'a str,
    },
    RemoveAttribute {
        node: &'a NodePtr,
        name: &'a str,
    },
    /// An attribute that has a namespace.
    SetAttributeNs {
        node: &'a NodePtr,
        attribute: Attribute,
    },
    /// An attribute that has a namespace.
    RemoveAttributeNs {
        node: &'a NodePtr,
        namespace: &'a str,
        local_name: &'a str,
    },
    SetTextContent {
        node: &'a NodePtr,
        text: String,
    },
    ReplaceChildren {
        node: &'a NodePtr,
        children: Vec<NodePtr>,
    },
    AttachShadow {
        host: &'a NodePtr,
        shadow_root: &'a NodePtr,
        mode: &'a str,
    },
}

/// The hierarchy steps of DOM "ensure pre-insertion validity" (steps 1, 2
/// and the Document case of 4): the `HierarchyRequestError` message when
/// inserting `node` into `parent` is invalid. The child/doctype checks of
/// steps 3, 5 and 6 are not enforced yet.
pub(crate) fn hierarchy_error(parent: &NodePtr, node: &NodePtr) -> Option<&'static str> {
    let parent_kind = &*parent.borrow();
    if matches!(
        parent_kind,
        Node::Text(_) | Node::Comment(_) | Node::Attr(_)
    ) {
        return Some("This node type does not support children.");
    }
    if matches!(&*node.borrow(), Node::Document { .. }) {
        return Some("Nodes of type '#document' may not be inserted inside nodes.");
    }
    if matches!(&*node.borrow(), Node::Attr(_)) {
        return Some("Nodes of type 'Attr' may not be inserted inside nodes.");
    }
    // Shadow trees hang off their host's children, so this also covers the
    // spec's host-including ancestors.
    if contains_ptr(node, parent) {
        return Some("The new child element contains the parent.");
    }
    None
}

/// Refuse an insertion that would corrupt the tree (a cycle, or a Document
/// as a child). Bindings throw before reaching here; this guards every other
/// path, since tree walks recurse without cycle checks.
pub(super) fn rejected_insertion(
    registry: &Rc<NodeRegistry>,
    mutation: &DomMutation<'_>,
) -> Option<DomMutationResult> {
    let (parent, nodes, kind): (&NodePtr, Vec<&NodePtr>, _) = match mutation {
        DomMutation::AppendChild { parent, child } => {
            (parent, vec![*child], DomMutationKind::AppendChild)
        }
        DomMutation::PrependChild { parent, child } => {
            (parent, vec![*child], DomMutationKind::PrependChild)
        }
        DomMutation::InsertBefore {
            parent, new_child, ..
        } => (parent, vec![*new_child], DomMutationKind::InsertBefore),
        DomMutation::ReplaceChild {
            parent, new_child, ..
        } => (parent, vec![*new_child], DomMutationKind::ReplaceChild),
        DomMutation::ReplaceChildren { node, children } => (
            node,
            children.iter().collect(),
            DomMutationKind::ReplaceChildren,
        ),
        _ => return None,
    };
    let error = nodes
        .iter()
        .find_map(|node| hierarchy_error(parent, node))?;
    log::warn!(target: "aurora::dom", "rejected {kind:?}: {error}");
    Some(DomMutationResult {
        kind,
        render_synced: true,
        target_id: registry.register(parent.clone()),
        changed: false,
    })
}
