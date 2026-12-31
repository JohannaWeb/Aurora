//! The one place that changes a tree of nodes.
//!
//! An edit is checked before anything changes, and returns a [`ChangeSet`]
//! that says what did, for observers and the rendering.

use super::change::{ChangeSet, DomChange, DomError};
use super::{
    Attribute, DocumentMode, Node, NodePtr, attribute, clear_parent, parent_ptr, set_parent,
};

const MAX_DEPTH: usize = 100_000;

/// `None` for nodes that cannot have children.
fn read_children<R>(node: &NodePtr, read: impl FnOnce(&[NodePtr]) -> R) -> Option<R> {
    match &*node.borrow() {
        Node::Element(el) => Some(read(&el.children)),
        Node::Fragment(fragment) => Some(read(&fragment.children)),
        Node::Document { children, .. } => Some(read(children)),
        _ => None,
    }
}

/// `None` for nodes that cannot have children.
fn write_children<R>(node: &NodePtr, write: impl FnOnce(&mut Vec<NodePtr>) -> R) -> Option<R> {
    match &mut *node.borrow_mut() {
        Node::Element(el) => Some(write(&mut el.children)),
        Node::Fragment(fragment) => Some(write(&mut fragment.children)),
        Node::Document { children, .. } => Some(write(children)),
        _ => None,
    }
}

/// Whether `ancestor` is `node`, or an ancestor of it when a shadow root and
/// the contents of a template count as children of their host:
/// <https://dom.spec.whatwg.org/#concept-tree-host-including-inclusive-ancestor>.
pub(crate) fn is_host_including_ancestor(ancestor: &NodePtr, node: &NodePtr) -> bool {
    let mut current = Some(node.clone());
    // Bounded in case parent pointers ever form a loop
    for _ in 0..MAX_DEPTH {
        let Some(candidate) = current else {
            return false;
        };
        if candidate == *ancestor {
            return true;
        }
        current = parent_ptr(&candidate);
    }
    false
}

fn child_index(parent: &NodePtr, child: &NodePtr) -> Option<usize> {
    read_children(parent, |children| {
        children.iter().position(|it| it == child)
    })?
}

pub(crate) fn first_child(parent: &NodePtr) -> Option<NodePtr> {
    read_children(parent, |children| children.first().cloned())?
}

fn next_sibling_of(parent: &NodePtr, child: &NodePtr) -> Option<NodePtr> {
    let next = child_index(parent, child)? + 1;
    read_children(parent, |children| children.get(next).cloned())?
}

/// Takes `node` out of its tree; returns the parent it had.
fn detach(node: &NodePtr) -> Option<NodePtr> {
    let parent = parent_ptr(node)?;
    write_children(&parent, |children| {
        children.retain(|child| child != node);
    });
    clear_parent(node);
    Some(parent)
}

/// `node` out of its tree with the parent it had, or if it is a fragment, the
/// children it had.
fn take_nodes(node: &NodePtr) -> Vec<(NodePtr, Option<NodePtr>)> {
    if !node.is_fragment() {
        return vec![(node.clone(), detach(node))];
    }
    let nodes = write_children(node, std::mem::take).unwrap_or_default();
    let take = |child: NodePtr| {
        clear_parent(&child);
        (child, None)
    };
    nodes.into_iter().map(take).collect()
}

/// Inserts `node`, or the children of a fragment, before `reference`, or at
/// the end without one: <https://dom.spec.whatwg.org/#concept-node-pre-insert>.
pub(crate) fn insert_before(
    parent: &NodePtr,
    node: &NodePtr,
    reference: Option<&NodePtr>,
) -> Result<ChangeSet, DomError> {
    if read_children(parent, |_| ()).is_none() || is_host_including_ancestor(node, parent) {
        return Err(DomError::HierarchyRequest);
    }
    if reference.is_some_and(|reference| child_index(parent, reference).is_none()) {
        return Err(DomError::NotFound);
    }
    let reference = match reference {
        Some(reference) if reference == node => next_sibling_of(parent, node),
        reference => reference.cloned(),
    };

    let nodes = take_nodes(node);
    let index = reference.as_ref().and_then(|it| child_index(parent, it));
    write_children(parent, |children| {
        let index = index.unwrap_or(children.len());
        children.splice(index..index, nodes.iter().map(|(node, _)| node.clone()));
    });
    let mut changes = ChangeSet::new();
    for (child, previous_parent) in nodes {
        set_parent(&child, parent);
        changes.push(DomChange::ChildInserted {
            parent: parent.clone(),
            child,
            reference_child: reference.clone(),
            previous_parent,
        });
    }
    Ok(changes)
}

#[cfg(test)]
pub(crate) fn append_child(parent: &NodePtr, child: &NodePtr) -> Result<ChangeSet, DomError> {
    insert_before(parent, child, None)
}

pub(crate) fn remove_child(parent: &NodePtr, child: &NodePtr) -> Result<ChangeSet, DomError> {
    let index = child_index(parent, child).ok_or(DomError::NotFound)?;
    write_children(parent, |children| children.remove(index));
    clear_parent(child);
    let mut changes = ChangeSet::new();
    changes.push(DomChange::ChildRemoved {
        parent: parent.clone(),
        child: child.clone(),
    });
    Ok(changes)
}

/// <https://dom.spec.whatwg.org/#concept-node-replace>
pub(crate) fn replace_child(
    parent: &NodePtr,
    new_child: &NodePtr,
    old_child: &NodePtr,
) -> Result<ChangeSet, DomError> {
    if is_host_including_ancestor(new_child, parent) {
        return Err(DomError::HierarchyRequest);
    }
    child_index(parent, old_child).ok_or(DomError::NotFound)?;
    // What the new child goes before, found before either of them moves
    let mut reference = next_sibling_of(parent, old_child);
    if reference.as_ref().is_some_and(|it| it == new_child) {
        reference = next_sibling_of(parent, new_child);
    }

    let mut changes = remove_child(parent, old_child)?;
    let inserted = insert_before(parent, new_child, reference.as_ref())?;
    for change in inserted.changes() {
        changes.push(change.clone());
    }
    Ok(changes)
}

/// <https://dom.spec.whatwg.org/#concept-node-replace-all>
pub(crate) fn replace_children(
    parent: &NodePtr,
    new_children: Vec<NodePtr>,
) -> Result<ChangeSet, DomError> {
    let is_ancestor = |child: &NodePtr| is_host_including_ancestor(child, parent);
    if new_children.iter().any(is_ancestor) {
        return Err(DomError::HierarchyRequest);
    }
    let removed = write_children(parent, std::mem::take).ok_or(DomError::HierarchyRequest)?;
    removed.iter().for_each(clear_parent);

    let mut inserted = Vec::new();
    for child in &new_children {
        inserted.extend(take_nodes(child).into_iter().map(|(node, _)| node));
    }
    write_children(parent, |children| children.extend(inserted.iter().cloned()));
    for child in &inserted {
        set_parent(child, parent);
    }
    let mut changes = ChangeSet::new();
    changes.push(DomChange::ChildrenReplaced {
        parent: parent.clone(),
        removed,
        inserted,
    });
    Ok(changes)
}

/// The contents of a `<template>`, which script-created ones get on first use.
/// `None` for other nodes.
pub(crate) fn template_contents(node: &NodePtr) -> Option<NodePtr> {
    if !node.is_tag("template") {
        return None;
    }
    let contents = match &mut *node.borrow_mut() {
        Node::Element(el) => el
            .template_contents
            .get_or_insert_with(|| Node::document_fragment(Vec::new()))
            .clone(),
        _ => return None,
    };
    set_parent(&contents, node);
    Some(contents)
}

pub(crate) fn set_template_contents(node: &NodePtr, contents: NodePtr) {
    if let Node::Element(el) = &mut *node.borrow_mut() {
        el.template_contents = Some(contents.clone());
    }
    set_parent(&contents, node);
}

/// Makes the fragment `shadow_root` the shadow root of `host`, which has none.
pub(crate) fn attach_shadow(host: &NodePtr, shadow_root: &NodePtr) {
    if let Node::Element(el) = &mut *host.borrow_mut() {
        el.shadow_root = Some(shadow_root.clone());
    }
    set_parent(shadow_root, host);
}

/// Counts a loose fragment as contents of the template `owner`, which keeps the
/// contents it has.
pub(crate) fn set_template_owner(fragment: &NodePtr, owner: &NodePtr) {
    set_parent(fragment, owner);
}

pub(crate) fn set_document_mode(node: &NodePtr, new_mode: DocumentMode) {
    if let Node::Document { mode, .. } = &mut *node.borrow_mut() {
        *mode = new_mode;
    }
}

/// Adds to the data of a text node; false if `node` is something else.
pub(crate) fn append_text(node: &NodePtr, more: &str) -> bool {
    match &mut *node.borrow_mut() {
        Node::Text(text) => text.content.push_str(more),
        _ => return false,
    }
    true
}

pub(crate) fn set_custom_element_defined(node: &NodePtr, defined: bool) {
    if let Node::Element(el) = &mut *node.borrow_mut() {
        el.custom_element_defined = defined;
    }
}

/// `node` is the `Attr` node of an attribute that `element` has from now on.
pub(crate) fn attach_attr(node: &NodePtr, element: &NodePtr) {
    if let Node::Attr(attr) = &mut *node.borrow_mut() {
        attr.attach(element);
    }
}

/// No element has the attribute of the `Attr` node any more, which had `value`.
pub(crate) fn detach_attr(node: &NodePtr, value: String) {
    if let Node::Attr(attr) = &mut *node.borrow_mut() {
        attr.detach(value);
    }
}

/// Sets an attribute that has a namespace; returns the value it had.
pub(crate) fn set_attribute_ns(node: &NodePtr, attribute: Attribute) -> Option<String> {
    match &mut *node.borrow_mut() {
        Node::Element(el) => el.attributes.set(attribute),
        _ => None,
    }
}

pub(crate) fn remove_attribute_ns(
    node: &NodePtr,
    namespace: &str,
    local_name: &str,
) -> Option<Attribute> {
    match &mut *node.borrow_mut() {
        Node::Element(el) => el.attributes.remove(Some(namespace), local_name),
        _ => None,
    }
}

pub(crate) fn set_attribute(
    node: &NodePtr,
    name: String,
    value: String,
) -> Result<ChangeSet, DomError> {
    let old_value = {
        let mut b = node.borrow_mut();
        match &mut *b {
            Node::Element(el) => el
                .attributes
                .set(attribute(None, None, &name, value.clone())),
            _ => return Err(DomError::NotSupported),
        }
    };
    let mut changes = ChangeSet::new();
    changes.push(DomChange::AttributeSet {
        node: node.clone(),
        name,
        old_value,
        new_value: value,
    });
    Ok(changes)
}

pub(crate) fn remove_attribute(node: &NodePtr, name: &str) -> Result<ChangeSet, DomError> {
    let old_value = {
        let mut b = node.borrow_mut();
        match &mut *b {
            Node::Element(el) => el.attributes.remove(None, name).map(|it| it.value),
            _ => return Err(DomError::NotSupported),
        }
    };
    let mut changes = ChangeSet::new();
    if old_value.is_some() {
        changes.push(DomChange::AttributeRemoved {
            node: node.clone(),
            name: name.to_string(),
            old_value,
        });
    }
    Ok(changes)
}

pub(crate) fn set_text(node: &NodePtr, value: String) -> Result<ChangeSet, DomError> {
    let old_value = {
        let mut b = node.borrow_mut();
        match &mut *b {
            Node::Text(t) | Node::Comment(t) => std::mem::replace(&mut t.content, value.clone()),
            _ => return Err(DomError::NotSupported),
        }
    };
    let mut changes = ChangeSet::new();
    changes.push(DomChange::TextChanged {
        node: node.clone(),
        old_value,
        new_value: value,
    });
    Ok(changes)
}
