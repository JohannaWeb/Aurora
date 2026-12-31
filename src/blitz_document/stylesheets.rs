//! The stylesheets of a page as script sees them (CSSOM), and what script did
//! to them.

use std::collections::{BTreeMap, BTreeSet};

use blitz_dom::{BaseDocument, CssomError, StylesheetId};
use style::stylesheets::Origin;

use crate::dom::NodePtr;

use super::BlitzDocument;
use super::paint::catch_stylo_panic;

/// A stylesheet as script holds on to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SheetKey {
    /// The one that a `<style>` or `<link>` had at `version`. It is gone once
    /// the element has another one, or none.
    Element { owner: NodePtr, version: u64 },
    /// One that script made.
    Constructed(u64),
}

/// The constructed stylesheet that text is parsed into to look at its rules.
/// It never applies to anything.
const SCRATCH: u64 = 0;

/// What only script knows about the stylesheets. It has to be done again when
/// the document is built anew.
#[derive(Default)]
pub(super) struct ScriptedSheets {
    constructed: BTreeSet<u64>,
    /// The versions of the elements' ones that script changed the rules of.
    changed: BTreeSet<u64>,
    /// What the versions of an earlier document are in this one.
    renumbered: BTreeMap<u64, u64>,
    /// What is in [`SCRATCH`].
    scratch: Option<String>,
}

impl BlitzDocument {
    /// The version of the stylesheet that `owner` has now, if it has any.
    pub(crate) fn sheet_version(&self, owner: &NodePtr) -> Option<u64> {
        self.inner
            .stylesheet_version(self.blitz_node_id_for_dom(owner)?)
    }

    /// Changes with the set of stylesheets that belong to elements.
    pub(crate) fn sheet_generation(&self) -> u64 {
        self.inner.stylesheet_generation()
    }

    pub(crate) fn has_sheet(&self, key: &SheetKey) -> bool {
        self.sheet_id(key).is_some()
    }

    fn sheet_id(&self, key: &SheetKey) -> Option<StylesheetId> {
        let id = match key {
            SheetKey::Constructed(id) => StylesheetId::Constructed(*id),
            SheetKey::Element { owner, version } => {
                let renumbered = self.scripted_sheets.renumbered.get(version);
                if self.sheet_version(owner)? != *renumbered.unwrap_or(version) {
                    return None;
                }
                StylesheetId::Node(self.blitz_node_id_for_dom(owner)?)
            }
        };
        self.inner.stylesheet(id).map(|_| id)
    }

    /// `read` with the stylesheet; `None` if it is gone.
    pub(crate) fn read_sheet<R>(
        &self,
        key: &SheetKey,
        read: impl FnOnce(&BaseDocument, StylesheetId) -> Option<R>,
    ) -> Option<R> {
        let id = self.sheet_id(key)?;
        catch_stylo_panic("reading a stylesheet", || read(&self.inner, id)).flatten()
    }

    /// `change` the stylesheet. Whatever it applies to is styled again.
    pub(crate) fn change_sheet<R>(
        &mut self,
        key: &SheetKey,
        change: impl FnOnce(&mut BaseDocument, StylesheetId) -> Result<R, CssomError>,
    ) -> Result<R, CssomError> {
        let id = self.sheet_id(key).ok_or(CssomError::NotFound)?;
        let inner = &mut self.inner;
        let changed = catch_stylo_panic("changing a stylesheet", || change(inner, id))
            .unwrap_or(Err(CssomError::InvalidState))?;
        self.needs_resolve = true;
        if let StylesheetId::Node(node_id) = id
            && let Some(version) = self.inner.stylesheet_version(node_id)
        {
            self.scripted_sheets.changed.insert(version);
        }
        Ok(changed)
    }

    /// Makes the constructed stylesheet `id`.
    pub(crate) fn construct_sheet(&mut self, id: u64, css: &str, media: &str) {
        self.inner.set_constructed_stylesheet(id, css, media);
        self.scripted_sheets.constructed.insert(id);
        self.needs_resolve = true;
    }

    /// Parses `css` for a look at its rules, and says where they are.
    pub(crate) fn scratch_sheet(&mut self, css: &str) -> SheetKey {
        if self.scripted_sheets.scratch.as_deref() != Some(css) {
            self.inner.set_constructed_stylesheet(SCRATCH, css, "");
            self.scripted_sheets.scratch = Some(css.to_owned());
        }
        SheetKey::Constructed(SCRATCH)
    }

    /// Has the text of the rules that are in the scratch sheet now, after a
    /// change to them.
    pub(crate) fn changed_scratch(&mut self) -> String {
        let css = self.sheet_text(StylesheetId::Constructed(SCRATCH));
        self.scripted_sheets.scratch = Some(css.clone());
        css
    }

    /// The rules of a stylesheet as text.
    fn sheet_text(&self, id: StylesheetId) -> String {
        let count = self.inner.stylesheet_rule_count(id, &[]).unwrap_or(0);
        (0..count)
            .filter_map(|index| self.inner.stylesheet_rule_info(id, &[index]))
            .fold(String::new(), |css, rule| css + &rule.css_text + "\n")
    }

    /// Has the constructed stylesheets `ids` apply to the document, or to the
    /// tree of a shadow root.
    pub(crate) fn adopt_sheets(&mut self, root: &NodePtr, ids: &[u64]) {
        let root_id = if root.is_document() {
            None
        } else if let Some(id) = self.blitz_node_id_for_dom(root) {
            Some(id)
        } else {
            // It gets them when it is put in the document
            return;
        };
        self.inner.adopt_stylesheets(root_id, ids);
        self.needs_resolve = true;
    }

    /// Does what script did to the stylesheets of `old` to those of this
    /// document, which was built from the same nodes to replace it.
    pub(crate) fn take_over_sheets(&mut self, old: &Self) {
        for &id in &old.scripted_sheets.constructed {
            let from = StylesheetId::Constructed(id);
            let media = old.inner.stylesheet_media(from).unwrap_or_default();
            self.construct_sheet(id, &old.sheet_text(from), &media);
            let disabled = old.inner.stylesheet_disabled(from);
            self.inner.set_stylesheet_disabled(from, disabled);
        }
        self.inner
            .adopt_stylesheets(None, old.inner.adopted_stylesheets(None));

        for owner in old.inner.stylesheet_owner_nodes() {
            let (Some(old_version), Some(node_id)) = (
                old.inner.stylesheet_version(owner),
                old.dom_node_for_blitz_id(owner)
                    .and_then(|node| self.blitz_node_id_for_dom(&node)),
            ) else {
                continue;
            };
            // A linked one that is still on its way comes without the changes
            if !self.inner.node_has_stylesheet(node_id) {
                continue;
            }
            let from = StylesheetId::Node(owner);
            if old.scripted_sheets.changed.contains(&old_version) {
                let css = old.sheet_text(from);
                let sheet = self.inner.make_stylesheet(css, Origin::Author);
                self.inner.add_stylesheet_for_node(sheet, node_id);
                let version = self.inner.stylesheet_version(node_id);
                self.scripted_sheets.changed.extend(version);
                let disabled = old.inner.stylesheet_disabled(from);
                let id = StylesheetId::Node(node_id);
                self.inner.set_stylesheet_disabled(id, disabled);
                let media = old.inner.stylesheet_media(from).unwrap_or_default();
                self.inner.update_stylesheet_media(id, &media);
            }
            let Some(version) = self.inner.stylesheet_version(node_id) else {
                continue;
            };
            let renumbered = &mut self.scripted_sheets.renumbered;
            renumbered.insert(old_version, version);
            // Those of the documents before that one
            for (earlier, later) in &old.scripted_sheets.renumbered {
                if *later == old_version {
                    renumbered.insert(*earlier, version);
                }
            }
        }
        self.needs_resolve = true;
    }
}
