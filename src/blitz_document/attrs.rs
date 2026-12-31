use blitz_dom::{DocumentMutator, NodeId};
use markup5ever::{LocalName, QualName, local_name, namespace_prefix, ns};

use crate::dom::{Attribute, AttributeExt, AttributeList, NodePtr};

#[cfg(any(test, debug_assertions))]
use std::collections::BTreeMap;

use super::BlitzDocument;
use super::mapping::{MirrorMutationFailure, MirrorOp};
use super::paint::catch_stylo_panic;
use super::text_fields::masked;

impl BlitzDocument {
    pub fn sync_set_attribute(&mut self, node: &NodePtr, name: &str, value: &str) -> bool {
        let op = MirrorOp::for_node("sync_set_attribute", node);
        let Some(node_id) = self.blitz_node_id_for_dom(node) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let is_shown = name == "value" && is_password(node);
        let value = if is_shown { &masked(value) } else { value };
        let updated = catch_stylo_panic("setting DOM attribute in Blitz document", || {
            let mut mutator = self.inner.mutate();
            mutator.set_attribute(node_id, attr_qual_name_from_str(name), value);
            if name == "type" {
                show_value_for_type(&mut mutator, node_id, node);
            }
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(node_id), updated);
        updated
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
            if name == "type" {
                show_value_for_type(&mut mutator, node_id, node);
            }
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
        let desired = node.read_attributes(mirrored_attributes);
        let desired = desired.unwrap_or_default();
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
            let element = self.inner.get_node(node_id);
            let element = element.and_then(|node| node.data.downcast_element());
            let existing = element.map_or_else(Vec::new, |element| element.attrs.to_vec());

            let mut mutator = self.inner.mutate();
            // Remove attributes that are no longer present in the DOM.
            for Attribute { name, .. } in &existing {
                if !desired.iter().any(|it| it.name == *name) {
                    mutator.clear_attribute(node_id, name.clone());
                }
            }
            // Add new attributes and update those whose value changed.
            for attribute in desired.iter().filter(|it| !existing.contains(it)) {
                mutator.set_attribute(node_id, attribute.name.clone(), &attribute.value);
            }
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(node_id), updated);
        updated
    }

    /// Whether a custom element is defined, for `:defined` in stylesheets.
    pub fn sync_custom_element_defined(&mut self, node: &NodePtr, defined: bool) -> bool {
        let op = MirrorOp::for_node("sync_custom_element_defined", node);
        let Some(node_id) = self.blitz_node_id_for_dom(node) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let updated = catch_stylo_panic("defining a custom element in Blitz document", || {
            let mut mutator = self.inner.mutate();
            mutator.set_custom_element_defined(node_id, defined);
        })
        .is_some();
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

/// The attributes as the mirror knows them, by their qualified name. Blitz
/// shows what `value` says, so a password's is masked.
pub(super) fn mirrored_attributes(attributes: &[Attribute]) -> Vec<Attribute> {
    let is_password = attributes
        .value_of("type")
        .is_some_and(|kind| names_password(kind));
    let mirrored = |attribute: &Attribute| {
        let name = attr_qual_name_from_str(&attribute.qualified_name());
        let value = if is_password && name.local == local_name!("value") {
            masked(&attribute.value)
        } else {
            attribute.value.clone()
        };
        Attribute { name, value }
    };
    attributes.iter().map(mirrored).collect()
}

fn names_password(kind: &str) -> bool {
    kind.eq_ignore_ascii_case("password")
}

fn is_password(node: &NodePtr) -> bool {
    node.attribute("type")
        .is_some_and(|kind| names_password(&kind))
}

/// Another type can mask the value, or show it again.
fn show_value_for_type(mutator: &mut DocumentMutator<'_>, id: NodeId, node: &NodePtr) {
    if let Some(value) = node.attribute("value") {
        let is_password = is_password(node);
        let value = if is_password { masked(&value) } else { value };
        mutator.set_attribute(id, attr_qual_name_from_str("value"), &value);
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
