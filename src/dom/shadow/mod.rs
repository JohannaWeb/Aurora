//! Shadow trees as script sees them.
//!
//! A shadow root is a fragment parented under its host element and
//! kept in the host's `shadow_root`, apart from its children. Blitz assigns
//! nodes to slots for what it draws. What is here answers `assignedNodes()` and
//! `assignedSlot`, which also work in trees that aren't shown, and before Blitz
//! gets to it.

use super::node::Place;
use super::{NodeKind, NodePtr};

#[cfg(test)]
mod tests;

impl NodePtr {
    pub(crate) fn is_shadow_root(&self) -> bool {
        self.shadow_host().is_some()
    }

    /// The host of this shadow root; `None` for every other node.
    pub(crate) fn shadow_host(&self) -> Option<NodePtr> {
        if !self.is_fragment() {
            return None;
        }
        let parent = self.parent()?;
        (parent.shadow_root().as_ref() == Some(self)).then_some(parent)
    }

    /// The root of the shadow tree this is in; a shadow root is in its own.
    pub(crate) fn containing_shadow_root(&self) -> Option<NodePtr> {
        let mut root = self.clone();
        // The contents of a template are a tree of their own, wherever it is
        while !root.is_fragment() {
            root = root.parent()?;
        }
        root.is_shadow_root().then_some(root)
    }

    /// The constructed stylesheets that apply to the tree of this shadow root.
    #[cfg(test)]
    pub(crate) fn adopted_sheets(&self) -> Vec<u64> {
        let Some(Place { store, id }) = self.place() else {
            return Vec::new();
        };
        let document = store.document.borrow();
        document.adopted_stylesheets(Some(id)).to_vec()
    }

    /// Changes which those are. Nothing else has any that it keeps.
    pub(crate) fn set_adopted_sheets(&self, sheets: &[u64]) {
        let Some(Place { store, id }) = self.place().filter(|_| self.is_shadow_root()) else {
            return;
        };
        let mut document = store.document.borrow_mut();
        document.adopt_stylesheets(Some(id), sheets);
        drop(document);
        if store.is_shown(id) {
            store.note_change();
        }
    }

    fn is_slottable(&self) -> bool {
        matches!(self.kind(), NodeKind::Element | NodeKind::Text)
    }

    /// The slot this is shown in, whether or not its shadow tree is open.
    /// <https://dom.spec.whatwg.org/#find-a-slot>
    pub(crate) fn assigned_slot(&self) -> Option<NodePtr> {
        if !self.is_slottable() {
            return None;
        }
        let shadow_root = self.parent()?.shadow_root()?;
        first_slot(&shadow_root, &self.attribute("slot").unwrap_or_default())
    }

    /// The children of the host that are shown in this slot.
    /// <https://dom.spec.whatwg.org/#find-slottables>
    pub(crate) fn assigned_nodes(&self) -> Vec<NodePtr> {
        let Some(shadow_root) = self.containing_shadow_root() else {
            return Vec::new();
        };
        let name = self.attribute("name").unwrap_or_default();
        // Only the first of several slots with one name gets anything
        if first_slot(&shadow_root, &name).as_ref() != Some(self) {
            return Vec::new();
        }
        let is_assigned = |node: &NodePtr| {
            node.is_slottable() && node.attribute("slot").unwrap_or_default() == name
        };
        let host = shadow_root.shadow_host();
        let mut nodes = host.map(|host| host.children()).unwrap_or_default();
        nodes.retain(is_assigned);
        nodes
    }

    /// What this slot shows: the nodes assigned to it or its own children, with
    /// what they show in place of the slots among them.
    /// <https://dom.spec.whatwg.org/#find-flattened-slotables>
    pub(crate) fn flattened_assigned_nodes(&self) -> Vec<NodePtr> {
        let mut flattened = Vec::new();
        let mut pending = vec![self.clone()];
        while let Some(node) = pending.pop() {
            if !node.is_tag("slot") || node.containing_shadow_root().is_none() {
                flattened.push(node);
                continue;
            }
            let mut shown = node.assigned_nodes();
            if shown.is_empty() {
                shown = node.children();
                shown.retain(NodePtr::is_slottable);
            }
            pending.extend(shown.into_iter().rev());
        }
        // A slot outside of shadow trees shows nothing as one
        flattened.retain(|node| node != self);
        flattened
    }
}

/// The slot that nodes for the slot `name` go to.
fn first_slot(shadow_root: &NodePtr, name: &str) -> Option<NodePtr> {
    let is_named = |slot: &NodePtr| slot.attribute("name").unwrap_or_default() == name;
    let mut slots = shadow_root.subtree().filter(|node| node.is_tag("slot"));
    slots.find(is_named)
}
