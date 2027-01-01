//! Where nodes are kept: each page has a Blitz document, with everything its
//! scripts make in it, also documents and fragments that are never shown.
//!
//! A [`NodePtr`] is a handle to one of its nodes. A node has at most one, so
//! that script finds the same node again, also after it moved to the document
//! of another page. Nodes of trees that aren't shown are freed some time after
//! the last handle to a node of that tree is gone.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::mem::ManuallyDrop;
use std::rc::{Rc, Weak};

use blitz_dom::node::NodeFlags;
use blitz_dom::{BaseDocument, DocumentConfig, Node, NodeData, NodeId};

use super::node::{Handle, NodePtr, Place};
use super::{DocumentMode, moves};

/// How many nodes lose their handle before the first look for ones to free.
const FIRST_SWEEP: usize = 256;

pub(super) struct Store {
    pub document: RefCell<BaseDocument>,
    /// The handle of each node that has one, by the slot of the node's id.
    handles: RefCell<Vec<Weak<Handle>>>,
    /// The documents that are not in no-quirks mode.
    modes: RefCell<BTreeMap<NodeId, DocumentMode>>,
    /// The constructed stylesheets of the shadow roots that have some.
    adopted_sheets: RefCell<BTreeMap<NodeId, Vec<u64>>>,
    /// Nodes that may have to be freed, because they lost their handle.
    released: RefCell<Vec<NodeId>>,
    next_sweep: Cell<usize>,
    /// Where the last child was that somebody looked for, in any list.
    pub last_index: Cell<usize>,
}

thread_local! {
    /// For nodes that are made without a page. They move to one when they are
    /// put into it. Never dropped, as Blitz needs other thread locals for that.
    static LOOSE: ManuallyDrop<Rc<Store>> = ManuallyDrop::new(Store::new());
}

fn slot(id: NodeId) -> usize {
    // The lower half is the slot, the upper one tells its nodes apart
    (id.as_u64() & u64::from(u32::MAX)) as usize
}

impl Store {
    pub fn new() -> Rc<Self> {
        let config = DocumentConfig {
            // Listing the system's fonts takes longer than parsing a page
            font_ctx: Some(crate::blitz_document::fonts()),
            ..Default::default()
        };
        Rc::new(Self {
            document: RefCell::new(BaseDocument::new(config)),
            handles: RefCell::default(),
            modes: RefCell::default(),
            adopted_sheets: RefCell::default(),
            released: RefCell::default(),
            next_sweep: Cell::new(FIRST_SWEEP),
            last_index: Cell::default(),
        })
    }

    pub fn loose() -> Rc<Self> {
        LOOSE.with(|store| Rc::clone(store))
    }

    /// The document that is shown.
    pub fn root(self: &Rc<Self>) -> NodePtr {
        let root = self.document.borrow().root_node().id;
        self.handle(root)
    }

    pub fn create(self: &Rc<Self>, data: NodeData) -> NodePtr {
        if self.released.borrow().len() >= self.next_sweep.get() {
            self.sweep();
        }
        let id = self.document.borrow_mut().create_node(data);
        self.handle(id)
    }

    pub fn handle(self: &Rc<Self>, id: NodeId) -> NodePtr {
        let mut handles = self.handles.borrow_mut();
        let slot = slot(id);
        if handles.len() <= slot {
            handles.resize_with(slot + 1, Weak::new);
        }
        if let Some(handle) = handles[slot].upgrade() {
            return NodePtr::from(handle);
        }
        let place = Place {
            store: Rc::clone(self),
            id,
        };
        let handle = Rc::new(Handle::Stored(RefCell::new(place)));
        handles[slot] = Rc::downgrade(&handle);
        NodePtr::from(handle)
    }

    pub fn handles(self: &Rc<Self>, ids: &[NodeId]) -> Vec<NodePtr> {
        ids.iter().map(|id| self.handle(*id)).collect()
    }

    fn has_handle(&self, id: NodeId) -> bool {
        let handles = self.handles.borrow();
        handles
            .get(slot(id))
            .is_some_and(|it| it.strong_count() > 0)
    }

    pub fn mode(&self, document: NodeId) -> DocumentMode {
        let modes = self.modes.borrow();
        modes
            .get(&document)
            .copied()
            .unwrap_or(DocumentMode::NoQuirks)
    }

    pub fn set_mode(&self, document: NodeId, mode: DocumentMode) {
        self.modes.borrow_mut().insert(document, mode);
    }

    pub fn adopted_sheets(&self, shadow_root: NodeId) -> Vec<u64> {
        let sheets = self.adopted_sheets.borrow();
        sheets.get(&shadow_root).cloned().unwrap_or_default()
    }

    pub fn set_adopted_sheets(&self, shadow_root: NodeId, sheets: Vec<u64>) {
        self.adopted_sheets.borrow_mut().insert(shadow_root, sheets);
    }

    /// The handle of the node `id` is gone.
    pub fn release(&self, id: NodeId) {
        let is_shown = |document: &BaseDocument| {
            let node = document.get_node(id);
            node.is_none_or(|node| node.flags.is_in_document())
        };
        if !self.document.try_borrow().is_ok_and(|it| is_shown(&it)) {
            self.released.borrow_mut().push(id);
        }
    }

    /// Frees the trees that aren't shown and that nothing holds a node of.
    pub fn sweep(&self) {
        let released = self.released.take();
        let mut document = self.document.borrow_mut();
        let mut seen = HashSet::new();
        let mut visited = 0;
        let mut unused = Vec::new();
        for id in released {
            let root = tree_root(&document, id, &mut seen);
            let Some(root) = root.filter(|it| !it.flags.is_in_document()) else {
                continue;
            };
            let tree = whole_tree(&document, root.id);
            visited += tree.len();
            if !tree.iter().any(|id| self.has_handle(*id)) {
                unused.extend(tree);
            }
        }
        free(&mut document, &unused);
        let is_alive = |id: &NodeId| document.get_node(*id).is_some();
        self.modes.borrow_mut().retain(|id, _| is_alive(id));
        self.adopted_sheets
            .borrow_mut()
            .retain(|id, _| is_alive(id));
        // Large trees that stay are not looked through all the time
        self.next_sweep.set(FIRST_SWEEP.max(visited / 4));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.document.borrow().tree().len()
    }

    /// Moves the tree of `node`, which has no parent, to this document.
    pub fn adopt(self: &Rc<Self>, node: &NodePtr) {
        let Some(place) = node.place().filter(|it| !Rc::ptr_eq(&it.store, self)) else {
            return;
        };
        let source = place.store;
        let tree = whole_tree(&source.document.borrow(), place.id);
        let copies = moves::copy(
            &source.document.borrow(),
            &tree,
            &mut self.document.borrow_mut(),
        );
        for (old, new) in tree.iter().zip(copies) {
            if let Some(sheets) = source.adopted_sheets.borrow_mut().remove(old) {
                self.set_adopted_sheets(new, sheets);
            }
            let handle = source
                .handles
                .borrow_mut()
                .get_mut(slot(*old))
                .map(std::mem::take);
            let Some(handle) = handle.and_then(|it| it.upgrade()) else {
                continue;
            };
            let mut handles = self.handles.borrow_mut();
            if handles.len() <= slot(new) {
                handles.resize_with(slot(new) + 1, Weak::new);
            }
            handles[slot(new)] = Rc::downgrade(&handle);
            handle.move_to(Place {
                store: Rc::clone(self),
                id: new,
            });
        }
        free(&mut source.document.borrow_mut(), &tree);
    }
}

/// The top of the tree `id` is in, with shadow trees and the contents of
/// templates as part of the tree of the element that has them. `None` if the way
/// there leads past a node in `seen`; those on the way are added to it.
fn tree_root<'a>(
    document: &'a BaseDocument,
    id: NodeId,
    seen: &mut HashSet<NodeId>,
) -> Option<&'a Node> {
    let mut node = document.get_node(id)?;
    while seen.insert(node.id) {
        let Some(parent) = node.parent.and_then(|id| document.get_node(id)) else {
            return Some(node);
        };
        // Some fragments only know a template, which has other contents
        let contents = parent.element_data().and_then(|it| it.template_contents);
        if matches!(node.data, NodeData::Fragment) && contents != Some(node.id) {
            return Some(node);
        }
        node = parent;
    }
    None
}

/// `root` and all nodes that go wherever it goes, each after its parent.
pub(super) fn whole_tree(document: &BaseDocument, root: NodeId) -> Vec<NodeId> {
    let mut tree = Vec::new();
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        let Some(node) = document.get_node(id) else {
            continue;
        };
        tree.push(id);
        pending.extend(node.children.iter().rev());
        pending.extend(node.shadow_root_id());
        pending.extend(node.element_data().and_then(|it| it.template_contents));
    }
    tree
}

/// Frees the nodes of whole trees one by one, so that a deep one is no problem.
fn free(document: &mut BaseDocument, nodes: &[NodeId]) {
    for id in nodes {
        let Some(node) = document.get_node_mut(*id) else {
            continue;
        };
        node.parent = None;
        node.children.clear();
        if let Some(element) = node.element_data_mut() {
            element.shadow_root = None;
            element.template_contents = None;
        }
    }
    let mut mutator = document.mutate();
    for id in nodes {
        mutator.remove_and_drop_node(*id);
    }
}

/// Notes whether `root` and everything below it is shown.
pub(super) fn set_shown(document: &mut BaseDocument, root: NodeId, shown: bool) {
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        let Some(node) = document.get_node_mut(id) else {
            continue;
        };
        node.flags.set(NodeFlags::IS_IN_DOCUMENT, shown);
        pending.extend(node.children.iter());
        pending.extend(node.shadow_root_id());
    }
}
