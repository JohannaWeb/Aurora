use blitz_dom::node::ShadowRootMode;
use markup5ever::ns;

use crate::dom::NodePtr;

use super::BlitzDocument;
use super::build::{
    BlitzNodeMaps, attach_shadow_root, blitz_ids_for_dom_child, dom_children, is_shadow_root_node,
};
use super::mapping::{MirrorMutationFailure, MirrorOp, legacy_node_key, remove_subtree_mapping};
use super::paint::catch_stylo_panic;

impl BlitzDocument {
    #[allow(dead_code)]
    pub fn sync_append_child(&mut self, parent: &NodePtr, child: &NodePtr) -> bool {
        let op = MirrorOp {
            op_name: "sync_append_child",
            legacy_node: Some(legacy_node_key(child)),
            parent: Some(legacy_node_key(parent)),
            child: Some(legacy_node_key(child)),
            shadow_root: is_shadow_root_node(child),
        };
        let Some(parent_id) = self.blitz_node_id_for_dom(parent) else {
            self.record_mirror_failure(
                &MirrorOp {
                    legacy_node: Some(legacy_node_key(parent)),
                    ..op
                },
                MirrorMutationFailure::MissingMapping,
            );
            return false;
        };
        let parent_ns = self.node_namespace(parent_id).unwrap_or(ns!(html));
        let updated = catch_stylo_panic("appending DOM mutation into Blitz document", || {
            let child_ids = {
                let mut maps = BlitzNodeMaps {
                    legacy_to_blitz: &mut self.legacy_to_blitz,
                    blitz_to_legacy: &mut self.blitz_to_legacy,
                };
                let mut mutator = self.inner.mutate();
                blitz_ids_for_dom_child(&mut mutator, child, &parent_ns, &mut maps)
            };
            if child_ids.is_empty() {
                return false;
            }
            let mut mutator = self.inner.mutate();
            mutator.append_children(parent_id, &child_ids);
            true
        })
        .unwrap_or(false);
        let child_id = self.blitz_node_id_for_dom(child);
        self.finish_mirror_mutation(&op, child_id, updated);
        updated
    }

    pub fn sync_insert_before(
        &mut self,
        parent: &NodePtr,
        new_child: &NodePtr,
        ref_child: Option<&NodePtr>,
    ) -> bool {
        let op = MirrorOp {
            op_name: "sync_insert_before",
            legacy_node: Some(legacy_node_key(new_child)),
            parent: Some(legacy_node_key(parent)),
            child: Some(legacy_node_key(new_child)),
            shadow_root: is_shadow_root_node(new_child),
        };
        let Some(parent_id) = self.blitz_node_id_for_dom(parent) else {
            self.record_mirror_failure(
                &MirrorOp {
                    legacy_node: Some(legacy_node_key(parent)),
                    ..op
                },
                MirrorMutationFailure::MissingMapping,
            );
            return false;
        };
        let parent_ns = self.node_namespace(parent_id).unwrap_or(ns!(html));
        let anchor_id = ref_child.and_then(|node| self.blitz_node_id_for_dom(node));
        let updated = catch_stylo_panic("inserting DOM mutation into Blitz document", || {
            let child_ids = {
                let mut maps = BlitzNodeMaps {
                    legacy_to_blitz: &mut self.legacy_to_blitz,
                    blitz_to_legacy: &mut self.blitz_to_legacy,
                };
                let mut mutator = self.inner.mutate();
                blitz_ids_for_dom_child(&mut mutator, new_child, &parent_ns, &mut maps)
            };
            if child_ids.is_empty() {
                return false;
            }
            let mut mutator = self.inner.mutate();
            if let Some(anchor_id) = anchor_id {
                mutator.insert_nodes_before(anchor_id, &child_ids);
            } else {
                mutator.append_children(parent_id, &child_ids);
            }
            true
        })
        .unwrap_or(false);
        let child_id = self.blitz_node_id_for_dom(new_child);
        self.finish_mirror_mutation(&op, child_id, updated);
        updated
    }

    pub fn sync_remove_child(&mut self, child: &NodePtr) -> bool {
        let op = MirrorOp {
            op_name: "sync_remove_child",
            legacy_node: Some(legacy_node_key(child)),
            parent: crate::dom::parent_ptr(child).map(|parent| legacy_node_key(&parent)),
            child: Some(legacy_node_key(child)),
            shadow_root: is_shadow_root_node(child),
        };
        let Some(child_id) = self.blitz_node_id_for_dom(child) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let updated = catch_stylo_panic("removing DOM mutation from Blitz document", || {
            let mut mutator = self.inner.mutate();
            mutator.remove_node(child_id);
            true
        })
        .unwrap_or(false);
        if updated {
            let mut maps = BlitzNodeMaps {
                legacy_to_blitz: &mut self.legacy_to_blitz,
                blitz_to_legacy: &mut self.blitz_to_legacy,
            };
            remove_subtree_mapping(&self.inner, child_id, &mut maps);
        }
        self.finish_mirror_mutation(&op, Some(child_id), updated);
        updated
    }

    #[allow(dead_code)]
    pub fn sync_replace_child(
        &mut self,
        parent: &NodePtr,
        new_child: &NodePtr,
        old_child: &NodePtr,
    ) -> bool {
        let op = MirrorOp {
            op_name: "sync_replace_child",
            legacy_node: Some(legacy_node_key(new_child)),
            parent: Some(legacy_node_key(parent)),
            child: Some(legacy_node_key(new_child)),
            shadow_root: is_shadow_root_node(new_child) || is_shadow_root_node(old_child),
        };
        let Some(old_id) = self.blitz_node_id_for_dom(old_child) else {
            self.record_mirror_failure(
                &MirrorOp {
                    legacy_node: Some(legacy_node_key(old_child)),
                    ..op
                },
                MirrorMutationFailure::MissingMapping,
            );
            return false;
        };
        let parent_ns = self
            .blitz_node_id_for_dom(parent)
            .and_then(|id| self.node_namespace(id))
            .unwrap_or(ns!(html));
        let updated = catch_stylo_panic("replacing DOM mutation in Blitz document", || {
            let child_ids = {
                let mut maps = BlitzNodeMaps {
                    legacy_to_blitz: &mut self.legacy_to_blitz,
                    blitz_to_legacy: &mut self.blitz_to_legacy,
                };
                let mut mutator = self.inner.mutate();
                blitz_ids_for_dom_child(&mut mutator, new_child, &parent_ns, &mut maps)
            };
            if child_ids.is_empty() {
                return false;
            }
            let mut mutator = self.inner.mutate();
            mutator.replace_node_with(old_id, &child_ids);
            true
        })
        .unwrap_or(false);
        if updated {
            let mut maps = BlitzNodeMaps {
                legacy_to_blitz: &mut self.legacy_to_blitz,
                blitz_to_legacy: &mut self.blitz_to_legacy,
            };
            remove_subtree_mapping(&self.inner, old_id, &mut maps);
        }
        let new_id = self.blitz_node_id_for_dom(new_child);
        self.finish_mirror_mutation(&op, new_id.or(Some(old_id)), updated);
        updated
    }

    pub fn sync_attach_shadow_root(
        &mut self,
        host: &NodePtr,
        shadow_root: &NodePtr,
        mode: &str,
    ) -> bool {
        let op = MirrorOp {
            op_name: "sync_attach_shadow_root",
            legacy_node: Some(legacy_node_key(shadow_root)),
            parent: Some(legacy_node_key(host)),
            child: Some(legacy_node_key(shadow_root)),
            shadow_root: true,
        };
        let Some(host_id) = self.blitz_node_id_for_dom(host) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let mode = match mode {
            "closed" => ShadowRootMode::Closed,
            _ => ShadowRootMode::Open,
        };
        let updated = catch_stylo_panic("attaching ShadowRoot in Blitz document", || {
            let mut maps = BlitzNodeMaps {
                legacy_to_blitz: &mut self.legacy_to_blitz,
                blitz_to_legacy: &mut self.blitz_to_legacy,
            };
            let mut mutator = self.inner.mutate();
            attach_shadow_root(&mut mutator, host_id, shadow_root, mode, &mut maps);
            true
        })
        .unwrap_or(false);
        let shadow_id = self.blitz_node_id_for_dom(shadow_root);
        self.finish_mirror_mutation(&op, shadow_id, updated);
        updated
    }

    pub fn sync_replace_children(&mut self, parent: &NodePtr) -> bool {
        let op = MirrorOp::for_parent("sync_replace_children", parent);
        let Some(parent_id) = self.blitz_node_id_for_dom(parent) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let parent_ns = self.node_namespace(parent_id).unwrap_or(ns!(html));
        let updated = catch_stylo_panic("replacing DOM children in Blitz document", || {
            let existing_child_ids = self
                .inner
                .get_node(parent_id)
                .map(|node| node.children.clone())
                .unwrap_or_default();
            let mut maps = BlitzNodeMaps {
                legacy_to_blitz: &mut self.legacy_to_blitz,
                blitz_to_legacy: &mut self.blitz_to_legacy,
            };
            for child_id in existing_child_ids {
                remove_subtree_mapping(&self.inner, child_id, &mut maps);
            }
            {
                let mut mutator = self.inner.mutate();
                mutator.remove_and_drop_all_children(parent_id);
            }

            let child_ids = {
                let mut maps = BlitzNodeMaps {
                    legacy_to_blitz: &mut self.legacy_to_blitz,
                    blitz_to_legacy: &mut self.blitz_to_legacy,
                };
                let mut mutator = self.inner.mutate();
                let mut ids = Vec::new();
                for child in dom_children(parent) {
                    ids.extend(blitz_ids_for_dom_child(
                        &mut mutator,
                        &child,
                        &parent_ns,
                        &mut maps,
                    ));
                }
                ids
            };
            if !child_ids.is_empty() {
                let mut mutator = self.inner.mutate();
                mutator.append_children(parent_id, &child_ids);
            }
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(parent_id), updated);
        updated
    }
}
