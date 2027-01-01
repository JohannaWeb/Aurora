//! What the renderer has to do with the nodes of a page: it draws the document
//! that they are in.

use std::cell::{Ref, RefMut};
use std::collections::BTreeMap;
use std::rc::Rc;

use blitz_dom::{BaseDocument, Node, NodeId, ShadowRootMode};

use super::NodePtr;
use super::node::Place;
use super::store::Store;

/// The document that a page is drawn from. Script changes the same one, so it
/// can't be borrowed while anything asks a [`NodePtr`] to change, nor mutably
/// while anything asks one at all.
pub(crate) struct Page(Rc<Store>);

impl Page {
    /// The page whose nodes are below `document`. `None` if that isn't a
    /// document, or is one that script made.
    pub(crate) fn of(document: &NodePtr) -> Option<Self> {
        let Place { store, id } = document.place()?;
        let is_root = store.document.borrow().root_node().id == id;
        is_root.then_some(Self(store))
    }

    /// For a document that no script works on.
    pub(crate) fn without_script(document: BaseDocument) -> Self {
        Self(Store::with(document, true))
    }

    /// Draws the page with `document` from now on, which has no nodes yet.
    /// Returns what has become of the ids.
    pub(crate) fn show(&self, document: BaseDocument) -> BTreeMap<NodeId, NodeId> {
        self.0.show(document)
    }

    pub(crate) fn document(&self) -> Ref<'_, BaseDocument> {
        self.0.document.borrow()
    }

    pub(crate) fn document_mut(&self) -> RefMut<'_, BaseDocument> {
        self.0.document.borrow_mut()
    }

    /// Whether a node that is shown changed, and boxes have to follow.
    pub(crate) fn is_changed(&self) -> bool {
        self.0.is_changed()
    }

    /// The boxes have followed all changes.
    pub(crate) fn note_resolved(&self) {
        self.0.take_changed();
    }

    /// Whether the page can't be drawn as it is, because the renderer broke off
    /// in the middle of a change. [`Self::show`] gets it right again.
    pub(crate) fn is_damaged(&self) -> bool {
        self.0.is_damaged()
    }

    /// Has the renderer break off in the middle of a change.
    #[cfg(test)]
    pub(crate) fn break_off(&self) {
        let broken = self.0.mutate("testing", |_| panic!("broke off"));
        assert!(broken.is_none());
    }

    /// The id of a node of this page, whether it is shown or not.
    pub(crate) fn id(&self, node: &NodePtr) -> Option<NodeId> {
        let place = node.place()?;
        Rc::ptr_eq(&place.store, &self.0).then_some(place.id)
    }

    /// The id of a node that is shown, also in a shadow tree.
    pub(crate) fn shown_id(&self, node: &NodePtr) -> Option<NodeId> {
        self.id(node).filter(|id| self.0.is_shown(*id))
    }

    /// What script knows of the node or box `id`, which is the element that has
    /// it if the browser made it.
    pub(crate) fn node(&self, id: NodeId) -> Option<NodePtr> {
        let document = self.document();
        let mut node = document.get_node(id)?;
        let mut known = id;
        while let Some(parent) = node.parent.and_then(|id| document.get_node(id)) {
            if is_generated(node, parent) {
                known = parent.id;
            }
            node = parent;
        }
        Some(self.0.handle(known))
    }
}

/// Whether the browser made `node` to show something in or around `parent`.
fn is_generated(node: &Node, parent: &Node) -> bool {
    let is_hidden = |mode| mode == ShadowRootMode::UserAgent;
    node.is_anonymous()
        || [parent.before(), parent.after()].contains(&Some(node.id))
        || node.shadow_root_data().is_some_and(|it| is_hidden(it.mode))
}
