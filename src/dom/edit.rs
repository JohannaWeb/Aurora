//! The one place that changes a tree of nodes.
//!
//! An edit is checked before anything changes, and returns a [`ChangeSet`]
//! that says what did, for observers and the rendering.

use blitz_dom::node::Attributes as BlitzAttributes;
use blitz_dom::{NodeData, NodeId, ShadowRootData, ShadowRootMode};

use super::change::{ChangeSet, DomChange, DomError};
use super::node::Place;
use super::store::set_shown;
use super::version::tree_changed;
use super::{Attribute, DocumentMode, NodePtr, attribute, attributes};

const MAX_DEPTH: usize = 100_000;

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
        current = candidate.parent();
    }
    false
}

/// Whether nodes can be put into this one.
fn takes_children(node: &NodePtr) -> bool {
    use super::NodeKind::{Document, Element, Fragment};
    matches!(node.kind(), Document | Element | Fragment)
}

fn id_of(node: &NodePtr) -> Option<NodeId> {
    node.place().map(|place| place.id)
}

/// `None` also for a shadow root and the contents of a template, which are not
/// among the children of their parent.
fn child_index(parent: &NodePtr, child: &NodePtr) -> Option<usize> {
    child.parent().filter(|it| it == parent)?;
    child.index()
}

pub(crate) fn first_child(parent: &NodePtr) -> Option<NodePtr> {
    parent.child(0)
}

fn next_sibling_of(parent: &NodePtr, child: &NodePtr) -> Option<NodePtr> {
    parent.child(child_index(parent, child)? + 1)
}

/// Takes `node` out of its tree; returns the parent it had.
fn detach(node: &NodePtr) -> Option<NodePtr> {
    let parent = node.parent()?;
    let index = child_index(&parent, node);
    if let Some(index) = index {
        parent.write(|parent| parent.children.remove(index));
    }
    set_parent(node, None);
    Some(parent)
}

/// Says that `child` is below `parent` from now on, or in no tree. The list of
/// children is up to the caller.
fn set_parent(child: &NodePtr, parent: Option<&NodePtr>) {
    tree_changed();
    let Some(Place { store, id }) = child.place() else {
        return;
    };
    let parent = parent.and_then(id_of);
    let mut document = store.document.borrow_mut();
    let shows = |id| {
        document
            .get_node(id)
            .is_some_and(|it| it.flags.is_in_document())
    };
    let is_contents = document
        .get_node(id)
        .is_some_and(|node| matches!(node.data, NodeData::Fragment));
    let shown = !is_contents && parent.is_some_and(shows);
    if shown != shows(id) {
        set_shown(&mut document, id, shown);
    }
    if let Some(node) = document.get_node_mut(id) {
        node.parent = parent;
    }
}

/// Puts nodes that are in no tree among the children of `parent`.
fn attach(parent: &NodePtr, index: usize, nodes: &[NodePtr]) {
    let Some(Place { store, .. }) = parent.place() else {
        return;
    };
    nodes.iter().for_each(|node| store.adopt(node));
    let ids: Vec<_> = nodes.iter().filter_map(id_of).collect();
    parent.write(|parent| {
        let after = parent.children.split_off(index);
        parent.children.extend(ids.into_iter().chain(after));
    });
    nodes.iter().for_each(|node| set_parent(node, Some(parent)));
}

/// Takes all children out of `parent`.
fn take_children(parent: &NodePtr) -> Vec<NodePtr> {
    let children = parent.children();
    parent.write(|parent| parent.children.clear());
    children.iter().for_each(|child| set_parent(child, None));
    children
}

/// Puts the first nodes into a new one.
pub(super) fn adopt_children(parent: &NodePtr, children: Vec<NodePtr>) {
    for child in &children {
        detach(child);
    }
    attach(parent, 0, &children);
}

/// `node` out of its tree with the parent it had, or if it is a fragment, the
/// children it had.
fn take_nodes(node: &NodePtr) -> Vec<(NodePtr, Option<NodePtr>)> {
    if !node.is_fragment() {
        return vec![(node.clone(), detach(node))];
    }
    let children = take_children(node);
    children.into_iter().map(|child| (child, None)).collect()
}

/// Inserts `node`, or the children of a fragment, before `reference`, or at
/// the end without one: <https://dom.spec.whatwg.org/#concept-node-pre-insert>.
pub(crate) fn insert_before(
    parent: &NodePtr,
    node: &NodePtr,
    reference: Option<&NodePtr>,
) -> Result<ChangeSet, DomError> {
    if !takes_children(parent) || node.is_document() || is_host_including_ancestor(node, parent) {
        return Err(DomError::HierarchyRequest);
    }
    if reference.is_some_and(|reference| child_index(parent, reference).is_none()) {
        return Err(DomError::NotFound);
    }
    let reference = match reference {
        Some(reference) if reference == node => next_sibling_of(parent, node),
        reference => reference.cloned(),
    };

    let (nodes, previous_parents): (Vec<_>, Vec<_>) = take_nodes(node).into_iter().unzip();
    let index = reference.as_ref().and_then(|it| child_index(parent, it));
    let end = || parent.read(|node| node.children.len()).unwrap_or(0);
    attach(parent, index.unwrap_or_else(end), &nodes);
    let mut changes = ChangeSet::new();
    for (child, previous_parent) in nodes.into_iter().zip(previous_parents) {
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
    child_index(parent, child).ok_or(DomError::NotFound)?;
    detach(child);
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
    if new_child.is_document() || is_host_including_ancestor(new_child, parent) {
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
    if !takes_children(parent) || new_children.iter().any(is_ancestor) {
        return Err(DomError::HierarchyRequest);
    }
    let removed = take_children(parent);
    let mut inserted = Vec::new();
    for child in &new_children {
        inserted.extend(take_nodes(child).into_iter().map(|(node, _)| node));
    }
    attach(parent, 0, &inserted);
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
    if node.template_contents().is_none() {
        set_template_contents(node, &node.new_fragment());
    }
    node.template_contents()
}

/// Makes the fragment `contents` that of the template `node`.
pub(crate) fn set_template_contents(node: &NodePtr, contents: &NodePtr) {
    set_template_owner(contents, node);
    let id = id_of(contents);
    write_element(node, |element| element.template_contents = id);
}

/// Makes the fragment `shadow_root` the shadow root of `host`, which has none.
pub(crate) fn attach_shadow(host: &NodePtr, shadow_root: &NodePtr) {
    let Some(Place { store, .. }) = host.place().filter(|_| host.is_element()) else {
        return;
    };
    store.adopt(shadow_root);
    let data = ShadowRootData::new(ShadowRootMode::Open);
    shadow_root.write(|root| root.data = NodeData::ShadowRoot(Box::new(data)));
    let id = id_of(shadow_root);
    write_element(host, |element| element.shadow_root = id);
    set_parent(shadow_root, Some(host));
}

/// Counts a loose fragment as contents of the template `owner`, which keeps the
/// contents it has.
pub(crate) fn set_template_owner(fragment: &NodePtr, owner: &NodePtr) {
    if let Some(Place { store, .. }) = owner.place() {
        store.adopt(fragment);
    }
    set_parent(fragment, Some(owner));
}

pub(crate) fn set_document_mode(node: &NodePtr, mode: DocumentMode) {
    if let Some(place) = node.place() {
        place.store.set_mode(place.id, mode);
    }
}

/// Adds to the data of a text node; false if `node` is something else.
pub(crate) fn append_text(node: &NodePtr, more: &str) -> bool {
    let append = |node: &mut blitz_dom::Node| match &mut node.data {
        NodeData::Text(text) => {
            text.content.push_str(more);
            true
        }
        _ => false,
    };
    node.write(append) == Some(true)
}

pub(crate) fn set_custom_element_defined(node: &NodePtr, defined: bool) {
    if let Some(Place { store, id }) = node.place().filter(|_| node.is_element()) {
        let mut document = store.document.borrow_mut();
        document.mutate().set_custom_element_defined(id, defined);
    }
}

/// `node` is the `Attr` node of an attribute that `element` has from now on.
pub(crate) fn attach_attr(node: &NodePtr, element: &NodePtr) {
    if let Some(attr) = node.attr_node() {
        attr.borrow_mut().attach(element);
    }
}

/// No element has the attribute of the `Attr` node any more, which had `value`.
pub(crate) fn detach_attr(node: &NodePtr, value: String) {
    if let Some(attr) = node.attr_node() {
        attr.borrow_mut().detach(value);
    }
}

/// `None` for nodes that are not elements.
fn write_element<R>(
    node: &NodePtr,
    write: impl FnOnce(&mut blitz_dom::ElementData) -> R,
) -> Option<R> {
    node.write(|node| node.element_data_mut().map(write))?
}

fn write_attributes<R>(node: &NodePtr, write: impl FnOnce(&mut BlitzAttributes) -> R) -> Option<R> {
    write_element(node, |element| write(&mut element.attrs))
}

/// Sets an attribute that has a namespace; returns the value it had.
pub(crate) fn set_attribute_ns(node: &NodePtr, attribute: Attribute) -> Option<String> {
    write_attributes(node, |list| attributes::set(list, attribute))?
}

pub(crate) fn remove_attribute_ns(
    node: &NodePtr,
    namespace: &str,
    local_name: &str,
) -> Option<Attribute> {
    write_attributes(node, |list| {
        attributes::remove(list, Some(namespace), local_name)
    })?
}

pub(crate) fn set_attribute(
    node: &NodePtr,
    name: String,
    value: String,
) -> Result<ChangeSet, DomError> {
    let attribute = attribute(None, None, &name, value.clone());
    let set = |list: &mut BlitzAttributes| attributes::set(list, attribute);
    let old_value = write_attributes(node, set).ok_or(DomError::NotSupported)?;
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
    let remove = |list: &mut BlitzAttributes| attributes::remove(list, None, name);
    let removed = write_attributes(node, remove).ok_or(DomError::NotSupported)?;
    let mut changes = ChangeSet::new();
    if let Some(removed) = removed {
        changes.push(DomChange::AttributeRemoved {
            node: node.clone(),
            name: name.to_string(),
            old_value: Some(removed.value),
        });
    }
    Ok(changes)
}

pub(crate) fn set_text(node: &NodePtr, value: String) -> Result<ChangeSet, DomError> {
    let replace = |node: &mut blitz_dom::Node| match &mut node.data {
        NodeData::Text(text) => Some(std::mem::replace(&mut text.content, value.clone())),
        NodeData::Comment { contents } => Some(std::mem::replace(contents, value.clone())),
        _ => None,
    };
    let old_value = node
        .write(replace)
        .flatten()
        .ok_or(DomError::NotSupported)?;
    let mut changes = ChangeSet::new();
    changes.push(DomChange::TextChanged {
        node: node.clone(),
        old_value,
        new_value: value,
    });
    Ok(changes)
}
