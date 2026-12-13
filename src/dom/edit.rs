#![cfg_attr(not(test), allow(dead_code))]
//! Exclusive logical DOM editing primitives.
//!
//! All structural validation runs before mutating child vectors or parent
//! back-pointers, every `RefMut` borrow is dropped before returning, and edits
//! return a [`ChangeSet`] that separate consumers (observers, render mirrors,
//! diagnostics) process without re-entering the mutation logic.

use std::rc::Rc;

use super::change::{ChangeSet, DomChange, DomError};
use super::{Node, NodePtr, clear_parent, parent_ptr, set_parent};

fn is_container(node: &NodePtr) -> bool {
    matches!(&*node.borrow(), Node::Element(_) | Node::Document { .. })
}

fn is_fragment(node: &NodePtr) -> bool {
    matches!(&*node.borrow(), Node::Element(el) if el.tag_name == "#document-fragment")
}

/// True when `ancestor` is `node` or an inclusive parent-chain ancestor of `node`.
fn is_inclusive_ancestor(ancestor: &NodePtr, node: &NodePtr) -> bool {
    let mut cur = Some(node.clone());
    for _ in 0..100_000 {
        let Some(candidate) = cur else {
            return false;
        };
        if Rc::ptr_eq(&candidate, ancestor) {
            return true;
        }
        cur = parent_ptr(&candidate);
    }
    false
}

fn child_index(parent: &NodePtr, child: &NodePtr) -> Option<usize> {
    match &*parent.borrow() {
        Node::Element(el) => el.children.iter().position(|c| Rc::ptr_eq(c, child)),
        Node::Document { children, .. } => children.iter().position(|c| Rc::ptr_eq(c, child)),
        _ => None,
    }
}

fn next_sibling_of(parent: &NodePtr, child: &NodePtr) -> Option<NodePtr> {
    match &*parent.borrow() {
        Node::Element(el) => {
            let pos = el.children.iter().position(|c| Rc::ptr_eq(c, child))?;
            el.children.get(pos + 1).cloned()
        }
        Node::Document { children, .. } => {
            let pos = children.iter().position(|c| Rc::ptr_eq(c, child))?;
            children.get(pos + 1).cloned()
        }
        _ => None,
    }
}

fn detach_single(child: &NodePtr) -> Option<NodePtr> {
    let old_parent = parent_ptr(child)?;
    {
        let mut p = old_parent.borrow_mut();
        match &mut *p {
            Node::Element(el) => el.children.retain(|c| !Rc::ptr_eq(c, child)),
            Node::Document { children, .. } => children.retain(|c| !Rc::ptr_eq(c, child)),
            _ => {}
        }
    }
    clear_parent(child);
    Some(old_parent)
}

fn expand_if_fragment(node: &NodePtr) -> Vec<NodePtr> {
    if !is_fragment(node) {
        return vec![node.clone()];
    }
    let taken = {
        let mut b = node.borrow_mut();
        match &mut *b {
            Node::Element(el) => std::mem::take(&mut el.children),
            _ => Vec::new(),
        }
    };
    for child in &taken {
        clear_parent(child);
    }
    taken
}

/// Pre-insert `child` (or its fragment children) into `parent` before
/// `reference` (or at the end when `reference` is `None`).
pub(crate) fn insert_before(
    parent: &NodePtr,
    child: &NodePtr,
    reference: Option<&NodePtr>,
) -> Result<ChangeSet, DomError> {
    if !is_container(parent) {
        return Err(DomError::HierarchyRequest);
    }
    if is_inclusive_ancestor(child, parent) {
        return Err(DomError::HierarchyRequest);
    }
    if let Some(ref_node) = reference
        && child_index(parent, ref_node).is_none()
    {
        return Err(DomError::NotFound);
    }

    // DOM pre-insert step 4: if reference === child, replace reference with
    // child's next sibling BEFORE detaching child from parent.
    let effective_ref: Option<NodePtr> = match reference {
        Some(ref_node) if Rc::ptr_eq(ref_node, child) => next_sibling_of(parent, child),
        Some(ref_node) => Some(ref_node.clone()),
        None => None,
    };

    let nodes = expand_if_fragment(child);
    let mut changes = ChangeSet::new();
    for node in nodes {
        if is_inclusive_ancestor(&node, parent) {
            return Err(DomError::HierarchyRequest);
        }
        let previous_parent = detach_single(&node);
        {
            let mut p = parent.borrow_mut();
            let kids = match &mut *p {
                Node::Element(el) => &mut el.children,
                Node::Document { children, .. } => children,
                _ => return Err(DomError::HierarchyRequest),
            };
            match effective_ref
                .as_ref()
                .and_then(|r| kids.iter().position(|c| Rc::ptr_eq(c, r)))
            {
                Some(pos) => kids.insert(pos, node.clone()),
                None => kids.push(node.clone()),
            }
        }
        set_parent(&node, parent);
        changes.push(DomChange::ChildInserted {
            parent: parent.clone(),
            child: node,
            reference_child: effective_ref.clone(),
            previous_parent,
        });
    }
    Ok(changes)
}

pub(crate) fn append_child(parent: &NodePtr, child: &NodePtr) -> Result<ChangeSet, DomError> {
    insert_before(parent, child, None)
}

pub(crate) fn remove_child(parent: &NodePtr, child: &NodePtr) -> Result<ChangeSet, DomError> {
    if !is_container(parent) {
        return Err(DomError::NotFound);
    }
    let Some(pos) = child_index(parent, child) else {
        return Err(DomError::NotFound);
    };
    {
        let mut p = parent.borrow_mut();
        match &mut *p {
            Node::Element(el) => {
                el.children.remove(pos);
            }
            Node::Document { children, .. } => {
                children.remove(pos);
            }
            _ => return Err(DomError::NotFound),
        }
    }
    clear_parent(child);
    let mut changes = ChangeSet::new();
    changes.push(DomChange::ChildRemoved {
        parent: parent.clone(),
        child: child.clone(),
    });
    Ok(changes)
}

/// DOM Standard `replace` (parent, new_child, old_child): resolves
/// `referenceChild` BEFORE detaching so self-replacement and sibling moves
/// preserve exact child order.
pub(crate) fn replace_child(
    parent: &NodePtr,
    new_child: &NodePtr,
    old_child: &NodePtr,
) -> Result<ChangeSet, DomError> {
    if !is_container(parent) {
        return Err(DomError::HierarchyRequest);
    }
    if is_inclusive_ancestor(new_child, parent) {
        return Err(DomError::HierarchyRequest);
    }
    if child_index(parent, old_child).is_none() {
        return Err(DomError::NotFound);
    }

    let mut reference_child = next_sibling_of(parent, old_child);
    if reference_child
        .as_ref()
        .is_some_and(|rc| Rc::ptr_eq(rc, new_child))
    {
        reference_child = next_sibling_of(parent, new_child);
    }

    let mut changes = remove_child(parent, old_child)?;
    let insert_changes = insert_before(parent, new_child, reference_child.as_ref())?;
    for c in insert_changes.changes() {
        changes.push(c.clone());
    }
    Ok(changes)
}

/// DOM Standard `replace all` (`ParentNode.replaceChildren`).
pub(crate) fn replace_children(
    parent: &NodePtr,
    new_children: Vec<NodePtr>,
) -> Result<ChangeSet, DomError> {
    if !is_container(parent) {
        return Err(DomError::HierarchyRequest);
    }
    for candidate in &new_children {
        if is_inclusive_ancestor(candidate, parent) {
            return Err(DomError::HierarchyRequest);
        }
    }

    let removed = {
        let mut p = parent.borrow_mut();
        match &mut *p {
            Node::Element(el) => std::mem::take(&mut el.children),
            Node::Document { children, .. } => std::mem::take(children),
            _ => return Err(DomError::HierarchyRequest),
        }
    };
    for old in &removed {
        clear_parent(old);
    }

    let mut inserted = Vec::new();
    for item in new_children {
        for node in expand_if_fragment(&item) {
            let _ = detach_single(&node);
            set_parent(&node, parent);
            inserted.push(node);
        }
    }
    {
        let mut p = parent.borrow_mut();
        match &mut *p {
            Node::Element(el) => el.children.extend(inserted.iter().cloned()),
            Node::Document { children, .. } => children.extend(inserted.iter().cloned()),
            _ => return Err(DomError::HierarchyRequest),
        }
    }

    let mut changes = ChangeSet::new();
    changes.push(DomChange::ChildrenReplaced {
        parent: parent.clone(),
        removed,
        inserted,
    });
    Ok(changes)
}

pub(crate) fn set_attribute(
    node: &NodePtr,
    name: String,
    value: String,
) -> Result<ChangeSet, DomError> {
    let old_value = {
        let mut b = node.borrow_mut();
        match &mut *b {
            Node::Element(el) => el.attributes.insert(name.clone(), value.clone()),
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
            Node::Element(el) => el.attributes.remove(name),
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
