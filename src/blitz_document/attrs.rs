use markup5ever::{LocalName, QualName, namespace_prefix, ns};

use crate::dom::{Node, NodePtr};

#[cfg(any(test, debug_assertions))]
use std::collections::BTreeMap;

use super::BlitzDocument;
use super::mapping::{MirrorMutationFailure, MirrorMutationResult, MirrorOp};
use super::paint::catch_stylo_panic;

impl BlitzDocument {
    pub fn sync_set_attribute(&mut self, node: &NodePtr, name: &str, value: &str) -> bool {
        let op = MirrorOp::for_node("sync_set_attribute", node);
        let Some(node_id) = self.blitz_node_id_for_dom(node) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let updated = catch_stylo_panic("setting DOM attribute in Blitz document", || {
            let mut mutator = self.inner.mutate();
            mutator.set_attribute(node_id, attr_qual_name_from_str(name), value);
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(node_id), updated);
        updated
    }

    /// Shows `value` in a text input's rendering without touching the DOM's
    /// `value` attribute (an input's current value is separate from it). Blitz
    /// refreshes a text input's editor text whenever its `value` attribute is
    /// set, so this writes only the render tree's copy.
    pub fn show_text_input_value(&mut self, node: &NodePtr, value: &str) -> bool {
        self.sync_set_attribute(node, "value", value)
    }

    /// Reflects `checked` in a checkbox/radio input's rendering without
    /// modifying the legacy DOM's `checked` content attribute.
    pub fn show_checkbox_checked(&mut self, node: &NodePtr, checked: bool) -> bool {
        if checked {
            self.sync_set_attribute(node, "checked", "true")
        } else {
            self.sync_remove_attribute(node, "checked")
        }
    }

    pub fn sync_remove_attribute(&mut self, node: &NodePtr, name: &str) -> bool {
        let op = MirrorOp::for_node("sync_remove_attribute", node);
        let Some(node_id) = self.blitz_node_id_for_dom(node) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let updated = catch_stylo_panic("removing DOM attribute from Blitz document", || {
            let mut mutator = self.inner.mutate();
            mutator.clear_attribute(node_id, attr_qual_name_from_str(name));
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(node_id), updated);
        updated
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn sync_all_attributes(&mut self, node: &NodePtr) -> bool {
        let op = MirrorOp::for_node("sync_all_attributes", node);
        let Some(node_id) = self.blitz_node_id_for_dom(node) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let Ok(node_borrow) = node.try_borrow() else {
            self.record_mirror_mutation(
                &op,
                Some(node_id),
                MirrorMutationResult::Failed,
                Some(MirrorMutationFailure::SyncOperationFailed),
            );
            return false;
        };
        let attrs = match &*node_borrow {
            Node::Element(el) => el
                .attributes
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        drop(node_borrow);
        let updated = catch_stylo_panic("replacing DOM attributes in Blitz document", || {
            // Diff existing Blitz attributes against the desired DOM attributes
            // and apply only real changes. A blanket clear-all-then-set-all
            // churns every attribute; in particular clearing `href` on a
            // `<link>` whose stylesheet has not finished its async load makes
            // blitz-dom panic in `unload_stylesheet` (`unreachable!()` at
            // mutator.rs), which we catch but only by forcing a full snapshot
            // rebuild. Polymer re-stamps already-present attributes constantly,
            // so diffing keeps those as in-place value updates (set_attribute)
            // instead of a remove+add that trips the stylesheet-unload path.
            let existing: Vec<(QualName, String)> = self
                .inner
                .get_node(node_id)
                .and_then(|node| node.data.downcast_element())
                .map(|element| {
                    element
                        .attrs
                        .iter()
                        .map(|attr| (attr.name.clone(), attr.value.clone()))
                        .collect()
                })
                .unwrap_or_default();
            let desired: Vec<(QualName, String)> = attrs
                .iter()
                .map(|(name, value)| (attr_qual_name_from_str(name), value.clone()))
                .collect();

            let mut mutator = self.inner.mutate();
            // Remove attributes that are no longer present in the DOM.
            for (name, _) in &existing {
                if !desired.iter().any(|(dname, _)| dname == name) {
                    mutator.clear_attribute(node_id, name.clone());
                }
            }
            // Add new attributes and update those whose value changed.
            for (name, value) in &desired {
                let unchanged = existing
                    .iter()
                    .any(|(ename, evalue)| ename == name && evalue == value);
                if !unchanged {
                    mutator.set_attribute(node_id, name.clone(), value);
                }
            }
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(node_id), updated);
        updated
    }

    pub fn sync_text_node(&mut self, node: &NodePtr, text: &str) -> bool {
        let op = MirrorOp::for_node("sync_text_node", node);
        let Some(node_id) = self.blitz_node_id_for_dom(node) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let updated = catch_stylo_panic("setting DOM text in Blitz document", || {
            let mut mutator = self.inner.mutate();
            mutator.set_node_text(node_id, text);
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(node_id), updated);
        updated
    }
}

pub(super) fn attr_qual_name_from_str(name: &str) -> QualName {
    if let Some(local) = name.strip_prefix("xlink:") {
        return QualName {
            prefix: Some(namespace_prefix!("xlink")),
            ns: ns!(xlink),
            local: LocalName::from(local),
        };
    }
    if let Some(local) = name.strip_prefix("xml:") {
        return QualName {
            prefix: Some(namespace_prefix!("xml")),
            ns: ns!(xml),
            local: LocalName::from(local),
        };
    }
    if let Some(local) = name.strip_prefix("xmlns:") {
        return QualName {
            prefix: Some(namespace_prefix!("xmlns")),
            ns: ns!(xmlns),
            local: LocalName::from(local),
        };
    }
    if name == "xmlns" {
        return QualName {
            prefix: None,
            ns: ns!(xmlns),
            local: LocalName::from("xmlns"),
        };
    }

    QualName {
        prefix: None,
        ns: ns!(),
        local: LocalName::from(name),
    }
}

#[cfg(any(test, debug_assertions))]
pub(super) fn blitz_attrs_to_map(element: &blitz_dom::ElementData) -> BTreeMap<String, String> {
    element
        .attrs
        .iter()
        .map(|attr| (attr_qual_name_to_string(&attr.name), attr.value.clone()))
        .collect()
}

#[cfg(any(test, debug_assertions))]
pub(super) fn attr_qual_name_to_string(name: &QualName) -> String {
    match name.prefix.as_ref() {
        Some(prefix) => format!("{}:{}", prefix, name.local),
        None => name.local.to_string(),
    }
}
