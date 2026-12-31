#[cfg(any(test, debug_assertions))]
use crate::dom::{AttributeList, NodeKind, NodePtr};
#[cfg(any(test, debug_assertions))]
use blitz_dom::NodeId;

use super::BlitzDocument;
#[cfg(any(test, debug_assertions))]
use super::attrs::{attr_qual_name_to_string, blitz_attrs_to_map, mirrored_attributes};
#[cfg(any(test, debug_assertions))]
#[cfg(any(test, debug_assertions))]
use super::mapping::legacy_node_key;

#[cfg(any(test, debug_assertions))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorIntegrityError {
    pub operation: &'static str,
    pub legacy_node: Option<usize>,
    pub blitz_node: Option<NodeId>,
    pub message: String,
}

#[cfg(any(test, debug_assertions))]
impl MirrorIntegrityError {
    fn new(
        operation: &'static str,
        legacy_node: Option<usize>,
        blitz_node: Option<NodeId>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            operation,
            legacy_node,
            blitz_node,
            message: message.into(),
        }
    }
}

impl BlitzDocument {
    #[cfg(any(test, debug_assertions))]
    #[allow(dead_code)]
    pub fn validate_mirror_integrity(&self) -> Result<(), MirrorIntegrityError> {
        self.validate_mirror_integrity_for("manual validation")
    }

    #[cfg(any(test, debug_assertions))]
    fn validate_mirror_integrity_for(
        &self,
        operation: &'static str,
    ) -> Result<(), MirrorIntegrityError> {
        for (legacy_id, blitz_id) in &self.legacy_to_blitz {
            let Some(dom_node) = self.blitz_to_legacy.get(blitz_id) else {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(*legacy_id),
                    Some(*blitz_id),
                    "legacy_to_blitz entry has no reverse blitz_to_legacy entry",
                ));
            };
            let actual_legacy_id = legacy_node_key(dom_node);
            if actual_legacy_id != *legacy_id {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(*legacy_id),
                    Some(*blitz_id),
                    format!("reverse map points at different legacy node {actual_legacy_id}"),
                ));
            }
            let Some(blitz_node) = self.inner.get_node(*blitz_id) else {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(*legacy_id),
                    Some(*blitz_id),
                    "mapped Blitz node no longer exists",
                ));
            };
            self.validate_mapped_node_state(
                operation, dom_node, *legacy_id, *blitz_id, blitz_node,
            )?;
        }

        for (blitz_id, dom_node) in &self.blitz_to_legacy {
            let legacy_id = legacy_node_key(dom_node);
            match self.legacy_to_blitz.get(&legacy_id) {
                Some(mapped_blitz_id) if mapped_blitz_id == blitz_id => {}
                Some(mapped_blitz_id) => {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(*blitz_id),
                        format!("reverse map points at Blitz node {mapped_blitz_id}"),
                    ));
                }
                None => {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(*blitz_id),
                        "blitz_to_legacy entry has no reverse legacy_to_blitz entry",
                    ));
                }
            }
            if self.inner.get_node(*blitz_id).is_none() {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(legacy_id),
                    Some(*blitz_id),
                    "reverse-mapped Blitz node no longer exists",
                ));
            }
        }

        Ok(())
    }

    /// What is wrong with a mirrored node, apart from its children.
    #[cfg(any(test, debug_assertions))]
    fn content_mismatch(
        &self,
        dom_node: &NodePtr,
        blitz_id: NodeId,
        blitz_node: &blitz_dom::Node,
    ) -> Option<String> {
        use blitz_dom::NodeData;
        let problem = |is_wrong: bool, message: &str| is_wrong.then(|| message.to_string());
        let blitz_el = blitz_node.data.downcast_element();
        match dom_node.kind() {
            NodeKind::Text => {
                let NodeData::Text(shown) = &blitz_node.data else {
                    return problem(true, "legacy text node maps to non-text Blitz node");
                };
                let text = dom_node.text().unwrap_or_default();
                let shown = &shown.content;
                (*shown != text).then(|| format!("text mismatch: legacy={text:?} blitz={shown:?}"))
            }
            NodeKind::Doctype => problem(
                !matches!(&blitz_node.data, NodeData::Doctype(shown)
                    if Some(&**shown) == dom_node.doctype().as_ref()),
                "legacy doctype maps to a different Blitz node",
            ),
            NodeKind::Comment | NodeKind::Attr => problem(
                !matches!(blitz_node.data, NodeData::Comment { .. }),
                "legacy comment node maps to non-comment Blitz node",
            ),
            NodeKind::Fragment if dom_node.is_shadow_root() => {
                let host = dom_node.parent();
                let host_id = host.and_then(|host| self.blitz_node_id_for_dom(&host));
                let hosted = host_id
                    .and_then(|id| self.inner.get_node(id))
                    .and_then(blitz_dom::Node::shadow_root_id);
                let is_right = blitz_node.is_shadow_root()
                    && blitz_node.parent == host_id
                    && hosted == Some(blitz_id);
                (!is_right).then(|| format!("shadow root is not that of Blitz node {host_id:?}"))
            }
            NodeKind::Fragment => problem(
                !matches!(blitz_node.data, NodeData::Fragment),
                "legacy fragment maps to non-fragment Blitz node",
            ),
            NodeKind::Document => problem(
                !matches!(blitz_node.data, NodeData::Document(..)) && blitz_el.is_none(),
                "legacy document maps to non-document Blitz node",
            ),
            NodeKind::Element => {
                let Some(blitz_el) = blitz_el else {
                    return problem(true, "legacy element maps to non-element Blitz node");
                };
                let (name, shown) = (dom_node.name(), &blitz_el.name);
                if name.as_ref() != Some(shown) {
                    return Some(format!("name mismatch: legacy={name:?} blitz={shown:?}"));
                }
                let shown = blitz_attrs_to_map(blitz_el);
                dom_node.read_attributes(|attributes| {
                    for attribute in mirrored_attributes(attributes) {
                        let name = attr_qual_name_to_string(&attribute.name);
                        if shown.get(&name) != Some(&attribute.value) {
                            return Some(format!("attribute mismatch for {name:?}"));
                        }
                    }
                    let extra = shown.keys().find(|name| attributes.find(name).is_none())?;
                    Some(format!("unexpected Blitz attribute {extra:?}"))
                })?
            }
        }
    }

    #[cfg(any(test, debug_assertions))]
    fn validate_mapped_node_state(
        &self,
        operation: &'static str,
        dom_node: &NodePtr,
        legacy_id: usize,
        blitz_id: NodeId,
        blitz_node: &blitz_dom::Node,
    ) -> Result<(), MirrorIntegrityError> {
        if let Some(message) = self.content_mismatch(dom_node, blitz_id, blitz_node) {
            return Err(MirrorIntegrityError::new(
                operation,
                Some(legacy_id),
                Some(blitz_id),
                message,
            ));
        }

        let expected_children = dom_node
            .children()
            .into_iter()
            .filter_map(|child| self.blitz_node_id_for_dom(&child))
            .collect::<Vec<_>>();
        // Blitz gives native input controls internal button/label/text children.
        // Those have no JS DOM counterparts; mapped children still must match.
        let input_type = dom_node
            .attribute("type")
            .filter(|_| dom_node.is_tag("input"));
        let native_input = matches!(
            input_type.as_deref(),
            Some("file" | "button" | "submit" | "reset")
        );
        let actual_children: Vec<_> = blitz_node
            .children
            .iter()
            .copied()
            .filter(|id| !native_input || self.blitz_to_legacy.contains_key(id))
            .collect();
        if actual_children != expected_children {
            return Err(MirrorIntegrityError::new(
                operation,
                Some(legacy_id),
                Some(blitz_id),
                format!(
                    "child mapping mismatch for {}: blitz={:?} expected={expected_children:?}",
                    dom_node
                        .name()
                        .map_or("#node".into(), |name| name.local.to_string()),
                    actual_children,
                ),
            ));
        }

        for child_id in &expected_children {
            let Some(child_node) = self.inner.get_node(*child_id) else {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(legacy_id),
                    Some(*child_id),
                    "mapped child Blitz node no longer exists",
                ));
            };
            if child_node.parent != Some(blitz_id) {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(legacy_id),
                    Some(*child_id),
                    format!(
                        "child parent mismatch: child parent={:?} expected={blitz_id}",
                        child_node.parent
                    ),
                ));
            }
        }

        Ok(())
    }

    #[cfg(debug_assertions)]
    pub(super) fn debug_validate_mirror_after(
        &self,
        operation: &'static str,
    ) -> Result<(), MirrorIntegrityError> {
        self.validate_mirror_integrity_for(operation)
            .map_err(|error| {
                log::error!(
                    "Blitz mirror integrity check failed after {}: {:?}",
                    operation,
                    error
                );
                error
            })
    }

    #[cfg(not(debug_assertions))]
    pub(super) fn debug_validate_mirror_after(&self, _operation: &'static str) -> Result<(), ()> {
        Ok(())
    }
}
