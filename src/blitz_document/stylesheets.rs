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

/// A stylesheet as it is after what script did to it.
struct SheetCopy {
    css: String,
    media: String,
    disabled: bool,
}

/// The stylesheet of a `<style>` or `<link>`.
struct OwnedSheet {
    owner: NodePtr,
    version: u64,
    /// If script changed its rules.
    changed: Option<SheetCopy>,
}

/// All stylesheets that script may hold on to, for when the nodes move to
/// another document.
pub(super) struct ChangedSheets {
    constructed: Vec<(u64, SheetCopy)>,
    /// Those that apply to the document itself.
    adopted: Vec<u64>,
    owned: Vec<OwnedSheet>,
}

impl BlitzDocument {
    /// The version of the stylesheet that `owner` has now, if it has any.
    pub(crate) fn sheet_version(&self, owner: &NodePtr) -> Option<u64> {
        self.inner()
            .stylesheet_version(self.blitz_node_id_for_dom(owner)?)
    }

    /// Changes with the set of stylesheets that belong to elements.
    pub(crate) fn sheet_generation(&self) -> u64 {
        self.inner().stylesheet_generation()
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
        self.inner().stylesheet(id).map(|_| id)
    }

    /// `read` with the stylesheet; `None` if it is gone.
    pub(crate) fn read_sheet<R>(
        &self,
        key: &SheetKey,
        read: impl FnOnce(&BaseDocument, StylesheetId) -> Option<R>,
    ) -> Option<R> {
        let id = self.sheet_id(key)?;
        catch_stylo_panic("reading a stylesheet", || read(&self.inner(), id)).flatten()
    }

    /// `change` the stylesheet. Whatever it applies to is styled again.
    pub(crate) fn change_sheet<R>(
        &mut self,
        key: &SheetKey,
        change: impl FnOnce(&mut BaseDocument, StylesheetId) -> Result<R, CssomError>,
    ) -> Result<R, CssomError> {
        let id = self.sheet_id(key).ok_or(CssomError::NotFound)?;
        let change = || change(&mut self.inner_mut(), id);
        let changed = catch_stylo_panic("changing a stylesheet", change)
            .unwrap_or(Err(CssomError::InvalidState))?;
        self.needs_resolve = true;
        if let StylesheetId::Node(node_id) = id {
            let version = self.inner().stylesheet_version(node_id);
            self.scripted_sheets.changed.extend(version);
        }
        Ok(changed)
    }

    /// Makes the constructed stylesheet `id`.
    pub(crate) fn construct_sheet(&mut self, id: u64, css: &str, media: &str) {
        self.inner_mut().set_constructed_stylesheet(id, css, media);
        self.scripted_sheets.constructed.insert(id);
        self.needs_resolve = true;
    }

    /// Parses `css` for a look at its rules, and says where they are.
    pub(crate) fn scratch_sheet(&mut self, css: &str) -> SheetKey {
        if self.scripted_sheets.scratch.as_deref() != Some(css) {
            self.inner_mut()
                .set_constructed_stylesheet(SCRATCH, css, "");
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
        let count = self.inner().stylesheet_rule_count(id, &[]).unwrap_or(0);
        (0..count)
            .filter_map(|index| self.inner().stylesheet_rule_info(id, &[index]))
            .fold(String::new(), |css, rule| css + &rule.css_text + "\n")
    }

    /// Has the constructed stylesheets `ids` apply to the document itself. Those
    /// of a shadow root are up to [`NodePtr::set_adopted_sheets`].
    pub(crate) fn adopt_sheets(&mut self, ids: &[u64]) {
        self.inner_mut().adopt_stylesheets(None, ids);
        self.needs_resolve = true;
    }

    fn sheet_copy(&self, id: StylesheetId) -> SheetCopy {
        SheetCopy {
            css: self.sheet_text(id),
            media: self.inner().stylesheet_media(id).unwrap_or_default(),
            disabled: self.inner().stylesheet_disabled(id),
        }
    }

    /// What [`Self::change_sheets_again`] needs, once there is another document.
    pub(super) fn changed_sheets(&self) -> ChangedSheets {
        let constructed = self.scripted_sheets.constructed.iter();
        let constructed = constructed
            .map(|id| (*id, self.sheet_copy(StylesheetId::Constructed(*id))))
            .collect();
        let owners: Vec<_> = self.inner().stylesheet_owner_nodes().collect();
        let of_owner = |id| {
            let version = self.inner().stylesheet_version(id)?;
            let is_changed = self.scripted_sheets.changed.contains(&version);
            Some(OwnedSheet {
                owner: self.dom_node_for_blitz_id(id)?,
                version,
                changed: is_changed.then(|| self.sheet_copy(StylesheetId::Node(id))),
            })
        };
        ChangedSheets {
            constructed,
            adopted: self.inner().adopted_stylesheets(None).to_vec(),
            owned: owners.into_iter().filter_map(of_owner).collect(),
        }
    }

    /// Does what script did to the stylesheets to those of the document that
    /// the same nodes are in now.
    pub(super) fn change_sheets_again(&mut self, sheets: ChangedSheets) {
        // That one starts without any of it
        self.scripted_sheets.scratch = None;
        self.scripted_sheets.changed.clear();
        for (id, sheet) in sheets.constructed {
            self.construct_sheet(id, &sheet.css, &sheet.media);
            let id = StylesheetId::Constructed(id);
            self.inner_mut().set_stylesheet_disabled(id, sheet.disabled);
        }
        self.adopt_sheets(&sheets.adopted);

        for OwnedSheet {
            owner,
            version: old_version,
            changed,
        } in sheets.owned
        {
            let Some(node_id) = self.blitz_node_id_for_dom(&owner) else {
                continue;
            };
            // A linked one that is still on its way comes without the changes
            if !self.inner().node_has_stylesheet(node_id) {
                continue;
            }
            if let Some(copy) = changed {
                let mut document = self.inner_mut();
                let sheet = document.make_stylesheet(copy.css, Origin::Author);
                document.add_stylesheet_for_node(sheet, node_id);
                let id = StylesheetId::Node(node_id);
                document.set_stylesheet_disabled(id, copy.disabled);
                document.update_stylesheet_media(id, &copy.media);
                let version = document.stylesheet_version(node_id);
                drop(document);
                self.scripted_sheets.changed.extend(version);
            }
            let Some(version) = self.inner().stylesheet_version(node_id) else {
                continue;
            };
            let renumbered = &mut self.scripted_sheets.renumbered;
            // Those of the documents before that one
            for later in renumbered.values_mut() {
                if *later == old_version {
                    *later = version;
                }
            }
            renumbered.insert(old_version, version);
        }
    }
}
