use blitz_dom::NodeId;

use crate::dom::NodePtr;

use std::collections::BTreeMap;

use super::BlitzDocument;
use super::build::{child_nodes_for_blitz, is_shadow_root_node};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MirrorMutationResult {
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MirrorMutationFailure {
    MissingMapping,
    SyncOperationFailed,
    DebugValidationFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorMutationTrace {
    pub op_id: u64,
    pub op_name: &'static str,
    pub legacy_node: Option<usize>,
    pub blitz_node: Option<NodeId>,
    pub parent: Option<usize>,
    pub child: Option<usize>,
    pub shadow_root: bool,
    pub result: MirrorMutationResult,
    pub failure: Option<MirrorMutationFailure>,
}

/// The descriptive fields a mirror sync op records the same way on both its
/// failure and success paths. Built once per op instead of being threaded
/// through two eight-argument telemetry calls. The reported `blitz_node` is
/// passed separately at each call site because it differs by phase (absent on a
/// missing-mapping failure) and by op (e.g. `sync_insert_before` resolves the
/// parent's id but reports the inserted child's). A few ops also record a
/// different `legacy_node` subject on failure than on success; those override
/// just that field on the failure path via `MirrorOp { legacy_node, ..op }`.
#[derive(Clone, Copy)]
pub(super) struct MirrorOp {
    pub(super) op_name: &'static str,
    pub(super) legacy_node: Option<usize>,
    pub(super) parent: Option<usize>,
    pub(super) child: Option<usize>,
    pub(super) shadow_root: bool,
}

impl MirrorOp {
    /// A mutation on a single node (attribute/text ops): the node is the
    /// subject, its parent is recorded for context, no `child`.
    pub(super) fn for_node(op_name: &'static str, node: &NodePtr) -> Self {
        MirrorOp {
            op_name,
            legacy_node: Some(legacy_node_key(node)),
            parent: crate::dom::parent_ptr(node).map(|p| legacy_node_key(&p)),
            child: None,
            shadow_root: is_shadow_root_node(node),
        }
    }

    /// A mutation on a parent's whole child list (clear/replace children): the
    /// parent is both subject and parent context.
    pub(super) fn for_parent(op_name: &'static str, parent: &NodePtr) -> Self {
        MirrorOp {
            op_name,
            legacy_node: Some(legacy_node_key(parent)),
            parent: Some(legacy_node_key(parent)),
            child: None,
            shadow_root: is_shadow_root_node(parent),
        }
    }
}

impl BlitzDocument {
    pub fn blitz_node_id_for_dom(&self, node: &NodePtr) -> Option<NodeId> {
        self.legacy_to_blitz.get(&legacy_node_key(node)).copied()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn render_node_id(
        &self,
        node: &NodePtr,
    ) -> Option<crate::dom::change::RenderNodeId<NodeId>> {
        let raw = self.blitz_node_id_for_dom(node)?;
        Some(crate::dom::change::RenderNodeId::new(
            self.snapshot_generation,
            raw,
        ))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn resolve_render_node_id(
        &self,
        id: crate::dom::change::RenderNodeId<NodeId>,
    ) -> Result<NodeId, crate::dom::change::MirrorError> {
        id.raw_if_current(self.snapshot_generation)
            .ok_or(crate::dom::change::MirrorError::StaleRenderHandle)
    }

    /// Serializes this Blitz render tree into a normalized structural snapshot
    /// (tag names, sorted attributes, text content) independent of internal
    /// slab `NodeId`s so incremental mirrors can be proven equivalent to fresh
    /// projections.
    #[cfg(test)]
    pub(crate) fn normalized_structure_snapshot(&self) -> String {
        let mut out = String::new();
        self.write_normalized_node(self.inner.root_node().id, &mut out);
        out
    }

    #[cfg(test)]
    fn write_normalized_node(&self, node_id: NodeId, out: &mut String) {
        let Some(node) = self.inner.get_node(node_id) else {
            return;
        };
        if let Some(el) = node.data.downcast_element() {
            out.push('<');
            out.push_str(&el.name.local);
            let mut attrs: Vec<(&str, &str)> = el
                .attrs()
                .iter()
                .map(|a| (a.name.local.as_ref(), a.value.as_str()))
                .collect();
            attrs.sort_unstable();
            for (k, v) in attrs {
                out.push(' ');
                out.push_str(k);
                out.push_str("=\"");
                out.push_str(v);
                out.push('"');
            }
            out.push('>');
            for &child_id in &node.children {
                self.write_normalized_node(child_id, out);
            }
            out.push_str("</");
            out.push_str(&el.name.local);
            out.push('>');
        } else if let Some(text) = node.text_data() {
            out.push_str("#text(");
            out.push_str(&text.content);
            out.push(')');
        } else {
            for &child_id in &node.children {
                self.write_normalized_node(child_id, out);
            }
        }
    }

    pub fn last_mirror_mutation_trace(&self) -> Option<&MirrorMutationTrace> {
        self.last_mirror_mutation.as_ref()
    }

    pub(super) fn record_mirror_mutation(
        &mut self,
        op: &MirrorOp,
        blitz_node: Option<NodeId>,
        result: MirrorMutationResult,
        failure: Option<MirrorMutationFailure>,
    ) {
        let trace = MirrorMutationTrace {
            op_id: self.next_mirror_op_id,
            op_name: op.op_name,
            legacy_node: op.legacy_node,
            blitz_node,
            parent: op.parent,
            child: op.child,
            shadow_root: op.shadow_root,
            result,
            failure,
        };
        self.next_mirror_op_id += 1;
        if matches!(
            std::env::var("AURORA_DEBUG_MIRROR_MUTATIONS").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
        ) {
            log::info!("Blitz mirror mutation trace: {:?}", trace);
        }
        self.last_mirror_mutation = Some(trace);
    }

    pub(super) fn record_mirror_failure(&mut self, op: &MirrorOp, failure: MirrorMutationFailure) {
        self.record_mirror_mutation(op, None, MirrorMutationResult::Failed, Some(failure));
    }

    pub(super) fn finish_mirror_mutation(
        &mut self,
        op: &MirrorOp,
        blitz_node: Option<NodeId>,
        updated: bool,
    ) {
        if updated {
            self.consecutive_panics = 0;
            self.needs_resolve = true;
            let validation_failed = self.debug_validate_mirror_after(op.op_name).is_err();
            self.record_mirror_mutation(
                op,
                blitz_node,
                if validation_failed {
                    MirrorMutationResult::Failed
                } else {
                    MirrorMutationResult::Succeeded
                },
                validation_failed.then_some(MirrorMutationFailure::DebugValidationFailed),
            );
        } else {
            self.record_mirror_mutation(
                op,
                blitz_node,
                MirrorMutationResult::Failed,
                Some(MirrorMutationFailure::SyncOperationFailed),
            );
        }
    }

    pub fn dom_node_for_blitz_id(&self, node_id: NodeId) -> Option<NodePtr> {
        self.blitz_to_legacy.get(&node_id).cloned()
    }
}

impl crate::dom::change::RenderSink for BlitzDocument {
    fn apply_change(
        &mut self,
        change: &crate::dom::change::DomChange,
    ) -> Result<(), crate::dom::change::MirrorError> {
        use crate::dom::change::{DomChange, MirrorError};
        let ok = match change {
            DomChange::ChildInserted {
                parent,
                child,
                reference_child: Some(reference),
                ..
            } => self.sync_insert_before(parent, child, Some(reference)),
            DomChange::ChildInserted {
                parent,
                child,
                reference_child: None,
                ..
            } => self.sync_append_child(parent, child),
            DomChange::ChildRemoved { child, .. } => self.sync_remove_child(child),
            DomChange::ChildrenReplaced { parent, .. } => self.sync_replace_children(parent),
            DomChange::AttributeSet {
                node,
                name,
                new_value,
                ..
            } => self.sync_set_attribute(node, name, new_value),
            DomChange::AttributeRemoved { node, name, .. } => {
                self.sync_remove_attribute(node, name)
            }
            DomChange::TextChanged {
                node, new_value, ..
            } => self.sync_text_node(node, new_value),
        };
        if ok {
            Ok(())
        } else {
            Err(MirrorError::SyncFailed)
        }
    }
}

pub(super) fn remove_subtree_mapping(
    node: &NodePtr,
    legacy_to_blitz: &mut BTreeMap<usize, NodeId>,
    blitz_to_legacy: &mut BTreeMap<NodeId, NodePtr>,
) {
    if let Some(blitz_id) = legacy_to_blitz.remove(&legacy_node_key(node)) {
        blitz_to_legacy.remove(&blitz_id);
    }
    for child in child_nodes_for_blitz(node) {
        remove_subtree_mapping(&child, legacy_to_blitz, blitz_to_legacy);
    }
}

pub(super) fn remove_blitz_subtree_mapping(
    node_id: NodeId,
    legacy_to_blitz: &mut BTreeMap<usize, NodeId>,
    blitz_to_legacy: &mut BTreeMap<NodeId, NodePtr>,
) {
    let Some(dom_node) = blitz_to_legacy.remove(&node_id) else {
        return;
    };
    legacy_to_blitz.remove(&legacy_node_key(&dom_node));
    for child in child_nodes_for_blitz(&dom_node) {
        if let Some(child_id) = legacy_to_blitz.get(&legacy_node_key(&child)).copied() {
            remove_blitz_subtree_mapping(child_id, legacy_to_blitz, blitz_to_legacy);
        }
    }
}

pub(super) fn legacy_node_key(node: &NodePtr) -> usize {
    std::rc::Rc::as_ptr(node) as usize
}
