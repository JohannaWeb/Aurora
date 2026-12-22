#[cfg(any(test, debug_assertions))]
use blitz_dom::NodeId;
#[cfg(any(test, debug_assertions))]
use markup5ever::LocalName;

#[cfg(any(test, debug_assertions))]
use crate::dom::{Node, NodePtr};

use super::BlitzDocument;
#[cfg(any(test, debug_assertions))]
use super::attrs::blitz_attrs_to_map;
#[cfg(any(test, debug_assertions))]
use super::build::{child_nodes_for_blitz, is_shadow_root_node};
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

    #[cfg(any(test, debug_assertions))]
    fn validate_mapped_node_state(
        &self,
        operation: &'static str,
        dom_node: &NodePtr,
        legacy_id: usize,
        blitz_id: NodeId,
        blitz_node: &blitz_dom::Node,
    ) -> Result<(), MirrorIntegrityError> {
        match &*dom_node.borrow() {
            Node::Document { .. } => {
                if !matches!(blitz_node.data, blitz_dom::NodeData::Document(..))
                    && blitz_node.data.downcast_element().is_none()
                {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "legacy document maps to non-document/non-fragment Blitz node",
                    ));
                }
            }
            Node::Text(text) => match &blitz_node.data {
                blitz_dom::NodeData::Text(blitz_text) if blitz_text.content == text.content => {}
                blitz_dom::NodeData::Text(blitz_text) => {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        format!(
                            "text mismatch: legacy={:?} blitz={:?}",
                            text.content, blitz_text.content
                        ),
                    ));
                }
                _ => {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "legacy text node maps to non-text Blitz node",
                    ));
                }
            },
            Node::Comment(_) | Node::Attr(_) => {
                if !matches!(blitz_node.data, blitz_dom::NodeData::Comment { .. }) {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "legacy comment node maps to non-comment Blitz node",
                    ));
                }
            }
            Node::Element(el) if is_shadow_root_node(dom_node) => {
                let Some(blitz_el) = blitz_node.data.downcast_element() else {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "shadow root maps to non-element Blitz node",
                    ));
                };
                if &*blitz_el.name.local != "div" {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        format!(
                            "shadow root synthetic node is <{}>, expected <div>",
                            blitz_el.name.local
                        ),
                    ));
                }
                if blitz_node
                    .data
                    .attr(LocalName::from("data-aurora-shadow-root"))
                    != Some("true")
                {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "shadow root synthetic node is missing data-aurora-shadow-root=true",
                    ));
                }
                let Some(host) = crate::dom::parent_ptr(dom_node) else {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "shadow root has no legacy host parent",
                    ));
                };
                if let Some(host_id) = self.blitz_node_id_for_dom(&host)
                    && blitz_node.parent != Some(host_id)
                {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        format!(
                            "shadow root parent mismatch: blitz={:?} expected={host_id}",
                            blitz_node.parent
                        ),
                    ));
                }
                if let Node::Element(host_el) = &*host.borrow() {
                    let expected_host_tag = host_el.tag_name.as_str();
                    if blitz_node
                        .data
                        .attr(LocalName::from("data-aurora-shadow-host"))
                        != Some(expected_host_tag)
                    {
                        return Err(MirrorIntegrityError::new(
                            operation,
                            Some(legacy_id),
                            Some(blitz_id),
                            format!("shadow host marker mismatch: expected {expected_host_tag}"),
                        ));
                    }
                }
                let _ = el;
            }
            Node::Element(el) => {
                let Some(blitz_el) = blitz_node.data.downcast_element() else {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "legacy element maps to non-element Blitz node",
                    ));
                };
                if &*blitz_el.name.local != el.tag_name.as_str() {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        format!(
                            "tag mismatch: legacy=<{}> blitz=<{}>",
                            el.tag_name, blitz_el.name.local
                        ),
                    ));
                }
                let blitz_attrs = blitz_attrs_to_map(blitz_el);
                for (name, value) in &el.attributes {
                    if blitz_attrs.get(name) != Some(value) {
                        return Err(MirrorIntegrityError::new(
                            operation,
                            Some(legacy_id),
                            Some(blitz_id),
                            format!("attribute mismatch for {name:?}"),
                        ));
                    }
                }
                for name in blitz_attrs.keys() {
                    if !el.attributes.contains_key(name) {
                        return Err(MirrorIntegrityError::new(
                            operation,
                            Some(legacy_id),
                            Some(blitz_id),
                            format!("unexpected Blitz attribute {name:?}"),
                        ));
                    }
                }
            }
        }

        let expected_children = child_nodes_for_blitz(dom_node)
            .into_iter()
            .filter_map(|child| self.blitz_node_id_for_dom(&child))
            .collect::<Vec<_>>();
        // Blitz gives native input controls internal button/label/text children.
        // Those have no JS DOM counterparts; mapped children still must match.
        let native_input = matches!(&*dom_node.borrow(), Node::Element(el)
            if el.tag_name == "input" && matches!(el.attributes.get("type").map(String::as_str),
                Some("file" | "button" | "submit" | "reset")));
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
                    match &*dom_node.borrow() {
                        Node::Element(el) => el.tag_name.as_str(),
                        _ => "#node",
                    },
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
