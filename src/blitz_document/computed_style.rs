use blitz_dom::NodeId;

use crate::dom::NodePtr;

use std::sync::{OnceLock, PoisonError};

use super::build::is_element_node;
use super::paint::catch_stylo_panic;
use super::{BlitzDocument, ComputedPseudo, STYLO_TRAVERSAL_LOCK};

impl BlitzDocument {
    /// Whether `name` is a web-exposed non-custom CSS property (longhand,
    /// shorthand, or enabled alias).
    pub fn is_exposed_non_custom_property(name: &str) -> bool {
        matches!(
            style::properties::PropertyId::parse_enabled_for_all_content(name),
            Ok(style::properties::PropertyId::NonCustom(_))
        )
    }

    /// Resolves and serializes a CSS property (longhand, shorthand, or custom
    /// `--*` property) for `node` (and optional `::before`/`::after` pseudo).
    pub fn computed_style_property(
        &mut self,
        node: &NodePtr,
        pseudo: Option<ComputedPseudo>,
        property: &str,
    ) -> Option<String> {
        let target_id = self.resolve_computed_target_id(node, pseudo)?;
        let _traversal = STYLO_TRAVERSAL_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        catch_stylo_panic("resolving computed style property", || {
            self.inner.resolved_style_value(target_id, property)
        })
    }

    /// Lists all exposed computed CSS property names (longhands plus active
    /// custom properties) for `node` when it has computed styles.
    pub fn computed_style_property_names(
        &mut self,
        node: &NodePtr,
        pseudo: Option<ComputedPseudo>,
    ) -> Vec<String> {
        let Some(target_id) = self.resolve_computed_target_id(node, pseudo) else {
            return Vec::new();
        };
        let Some(blitz_node) = self.inner.get_node(target_id) else {
            return Vec::new();
        };
        let primary = blitz_node.primary_styles();
        if primary.is_none() {
            let _traversal = STYLO_TRAVERSAL_LOCK
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let display = catch_stylo_panic("checking computed style display", || {
                self.inner.resolved_style_value(target_id, "display")
            })
            .unwrap_or_default();
            if display.is_empty() {
                return Vec::new();
            }
        }

        static LONGHAND_NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
        let longhands = LONGHAND_NAMES.get_or_init(|| {
            style::properties::ShorthandId::All
                .longhands()
                .map(|id| id.name())
                .collect()
        });

        let mut names: Vec<String> = longhands.iter().map(|&n| n.to_string()).collect();
        if let Some(styles) = primary {
            let custom = styles.custom_properties();
            for (name, _) in custom.inherited.iter() {
                names.push(format!("--{name}"));
            }
            for (name, _) in custom.non_inherited.iter() {
                if custom.inherited.get(name).is_none() {
                    names.push(format!("--{name}"));
                }
            }
        }
        names
    }

    fn resolve_computed_target_id(
        &mut self,
        node: &NodePtr,
        pseudo: Option<ComputedPseudo>,
    ) -> Option<NodeId> {
        if !is_element_node(node) {
            return None;
        }
        let host_id = self.blitz_node_id_for_dom(node)?;
        self.ensure_resolved();
        let target_id = match pseudo {
            None => host_id,
            Some(ComputedPseudo::Before) => {
                self.inner
                    .get_node(host_id)?
                    .data
                    .downcast_element()?
                    .before?
            }
            Some(ComputedPseudo::After) => {
                self.inner
                    .get_node(host_id)?
                    .data
                    .downcast_element()?
                    .after?
            }
        };
        Some(target_id)
    }
}
