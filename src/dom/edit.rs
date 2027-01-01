//! The one place that changes a tree of nodes.
//!
//! An edit is checked before anything changes. What is shown follows it.

use std::collections::HashSet;
use std::rc::Rc;

use blitz_dom::{DocumentMutator, NodeData, NodeId, ShadowRootData, ShadowRootMode};

use super::node::Place;
use super::store::Store;
use super::trees::set_shown;
use super::version::tree_changed;
use super::{DocumentMode, NodePtr};

pub(crate) use super::content::*;

const MAX_DEPTH: usize = 100_000;

/// Why an edit can't be made. Nothing has changed then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DomError {
    HierarchyRequest,
    NotFound,
    NotSupported,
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

/// Changes the tree along with its styles and boxes if the node `id` is shown.
/// Returns whether that is done, and nothing is left but to count the change.
fn change_shown(
    store: &Store,
    id: NodeId,
    context: &str,
    change: impl FnOnce(&mut DocumentMutator<'_>),
) -> bool {
    if !store.is_shown(id) {
        return false;
    }
    store.note_change();
    tree_changed();
    store.mutate(context, change).is_some()
}

/// Takes `node` out of its tree, if it is in one.
fn detach(node: &NodePtr) {
    let Some((parent, Place { store, id })) = node.parent().zip(node.place()) else {
        return;
    };
    if change_shown(&store, id, "removing a node", |it| it.remove_node(id)) {
        return;
    }
    let index = child_index(&parent, node);
    if let Some(index) = index {
        parent.write(|parent| parent.children.remove(index));
    }
    set_parent(node, None);
}

/// Says that `child` is below `parent` from now on, or in no tree. The list of
/// children is up to the caller.
fn set_parent(child: &NodePtr, parent: Option<&NodePtr>) {
    if let Some(Place { store, id }) = child.place() {
        set_parent_id(&store, id, parent.and_then(id_of));
    }
}

fn set_parent_id(store: &Store, id: NodeId, parent: Option<NodeId>) {
    tree_changed();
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
    let Some(Place { store, id }) = parent.place() else {
        return;
    };
    nodes.iter().for_each(|node| store.adopt(node));
    let ids: Vec<_> = nodes.iter().filter_map(id_of).collect();
    put_into(&store, id, index, &ids);
}

/// Puts the nodes `ids` of a page, which are in no tree, among the children of
/// its node `parent`.
pub(super) fn put_into(store: &Rc<Store>, parent: NodeId, index: usize, ids: &[NodeId]) {
    if ids.is_empty() {
        return;
    }
    let next = store
        .document
        .borrow()
        .get_node(parent)
        .and_then(|parent| parent.children.get(index).copied());
    let is_done = change_shown(store, parent, "inserting nodes", |mutator| match next {
        Some(next) => mutator.insert_nodes_before(next, ids),
        None => mutator.append_children(parent, ids),
    });
    if is_done {
        return;
    }
    let broke_off = store.is_shown(parent);
    if let Some(parent) = store.document.borrow_mut().get_node_mut(parent) {
        if broke_off {
            // It may have put them in already
            let ids: HashSet<_> = ids.iter().collect();
            parent.children.retain(|id| !ids.contains(id));
        }
        let index = index.min(parent.children.len());
        let after = parent.children.split_off(index);
        parent.children.extend(ids.iter().copied().chain(after));
    }
    for id in ids {
        set_parent_id(store, *id, Some(parent));
    }
}

/// Takes all children out of `parent`.
fn take_children(parent: &NodePtr) -> Vec<NodePtr> {
    let children = parent.children();
    let Some(Place { store, id }) = parent.place().filter(|_| !children.is_empty()) else {
        return children;
    };
    let take = |it: &mut DocumentMutator<'_>| drop(it.remove_all_children(id));
    if !change_shown(&store, id, "removing all children", take) {
        parent.write(|parent| parent.children.clear());
        children.iter().for_each(|child| set_parent(child, None));
    }
    children
}

/// Puts the first nodes into a new one.
pub(super) fn adopt_children(parent: &NodePtr, children: Vec<NodePtr>) {
    for child in &children {
        detach(child);
    }
    attach(parent, 0, &children);
}

/// `node` out of its tree, or if it is a fragment, the children it had.
fn take_nodes(node: &NodePtr) -> Vec<NodePtr> {
    if node.is_fragment() {
        return take_children(node);
    }
    detach(node);
    vec![node.clone()]
}

/// Inserts `node`, or the children of a fragment, before `reference`, or at
/// the end without one: <https://dom.spec.whatwg.org/#concept-node-pre-insert>.
pub(crate) fn insert_before(
    parent: &NodePtr,
    node: &NodePtr,
    reference: Option<&NodePtr>,
) -> Result<(), DomError> {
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

    let nodes = take_nodes(node);
    let index = reference.as_ref().and_then(|it| child_index(parent, it));
    let end = || parent.read(|node| node.children.len()).unwrap_or(0);
    attach(parent, index.unwrap_or_else(end), &nodes);
    Ok(())
}

#[cfg(test)]
pub(crate) fn append_child(parent: &NodePtr, child: &NodePtr) -> Result<(), DomError> {
    insert_before(parent, child, None)
}

pub(crate) fn remove_child(parent: &NodePtr, child: &NodePtr) -> Result<(), DomError> {
    child_index(parent, child).ok_or(DomError::NotFound)?;
    detach(child);
    Ok(())
}

/// <https://dom.spec.whatwg.org/#concept-node-replace>
pub(crate) fn replace_child(
    parent: &NodePtr,
    new_child: &NodePtr,
    old_child: &NodePtr,
) -> Result<(), DomError> {
    if new_child.is_document() || is_host_including_ancestor(new_child, parent) {
        return Err(DomError::HierarchyRequest);
    }
    child_index(parent, old_child).ok_or(DomError::NotFound)?;
    // What the new child goes before, found before either of them moves
    let mut reference = next_sibling_of(parent, old_child);
    if reference.as_ref().is_some_and(|it| it == new_child) {
        reference = next_sibling_of(parent, new_child);
    }

    remove_child(parent, old_child)?;
    insert_before(parent, new_child, reference.as_ref())
}

/// <https://dom.spec.whatwg.org/#concept-node-replace-all>
pub(crate) fn replace_children(
    parent: &NodePtr,
    new_children: Vec<NodePtr>,
) -> Result<(), DomError> {
    let is_ancestor = |child: &NodePtr| is_host_including_ancestor(child, parent);
    if !takes_children(parent) || new_children.iter().any(is_ancestor) {
        return Err(DomError::HierarchyRequest);
    }
    take_children(parent);
    let inserted: Vec<_> = new_children.iter().flat_map(take_nodes).collect();
    attach(parent, 0, &inserted);
    Ok(())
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
/// Whether script outside of it can get at it is for script's side to know.
pub(crate) fn attach_shadow(host: &NodePtr, shadow_root: &NodePtr) {
    let Some(Place { store, id: host_id }) = host.place().filter(|_| host.is_element()) else {
        return;
    };
    store.adopt(shadow_root);
    let Some(id) = id_of(shadow_root) else {
        return;
    };
    let mode = ShadowRootMode::Open;
    let attach = |it: &mut DocumentMutator<'_>| {
        it.attach_shadow_root(host_id, id, mode);
    };
    if change_shown(&store, host_id, "attaching a shadow root", attach) {
        return;
    }
    let data = ShadowRootData::new(mode);
    shadow_root.write(|root| root.data = NodeData::ShadowRoot(Box::new(data)));
    write_element(host, |element| element.shadow_root = Some(id));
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
pub(super) fn write_element<R>(
    node: &NodePtr,
    write: impl FnOnce(&mut blitz_dom::ElementData) -> R,
) -> Option<R> {
    node.write(|node| node.element_data_mut().map(write))?
}
