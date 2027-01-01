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

use blitz_dom::{BaseDocument, DocumentConfig, DocumentMutator, NodeData, NodeId, QualName};

use crate::blitz_document::catch_stylo_panic;

use super::node::{Handle, NodePtr, Place};
use super::trees::{free, loose_roots, make_element, tree_root, whole_tree};
use super::{Attribute, DocumentMode, edit, moves};

/// How many nodes lose their handle before the first look for ones to free.
const FIRST_SWEEP: usize = 256;

pub(super) struct Store {
    pub document: RefCell<BaseDocument>,
    /// The handle of each node that has one, by the slot of the node's id.
    handles: RefCell<Vec<Weak<Handle>>>,
    /// The documents that are not in no-quirks mode.
    modes: RefCell<BTreeMap<NodeId, DocumentMode>>,
    /// Whether the document has styles and boxes, which have to follow every
    /// change to a node. They are made when it is [shown](Self::show).
    is_rendered: Cell<bool>,
    /// Whether what is shown changed since somebody [asked](Self::take_changed).
    is_changed: Cell<bool>,
    /// Whether the renderer broke off in the middle of a change. The nodes are
    /// right, but what it knows about them may not be.
    is_damaged: Cell<bool>,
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
        Self::with(BaseDocument::new(config), false)
    }

    pub fn with(document: BaseDocument, is_rendered: bool) -> Rc<Self> {
        Rc::new(Self {
            document: RefCell::new(document),
            handles: RefCell::default(),
            modes: RefCell::default(),
            is_rendered: Cell::new(is_rendered),
            is_changed: Cell::default(),
            is_damaged: Cell::default(),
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

    /// Makes a node that is no element, see [`Self::create_element`].
    pub fn create(self: &Rc<Self>, data: NodeData) -> NodePtr {
        self.sweep_if_due();
        let id = self.document.borrow_mut().create_node(data);
        self.handle(id)
    }

    pub fn create_element(self: &Rc<Self>, name: QualName, attributes: Vec<Attribute>) -> NodePtr {
        self.sweep_if_due();
        let mut document = self.document.borrow_mut();
        let id = make_element(&mut document, name, attributes, self.is_rendered.get());
        drop(document);
        self.handle(id)
    }

    /// Whether changes to nodes have to go through [`Self::mutate`].
    pub fn is_rendered(&self) -> bool {
        self.is_rendered.get()
    }

    /// Whether the node is part of what is shown.
    pub fn is_shown(&self, id: NodeId) -> bool {
        let document = self.document.borrow();
        let node = document.get_node(id);
        self.is_rendered.get() && node.is_some_and(|node| node.flags.is_in_document())
    }

    /// Changes nodes along with their styles and boxes. `None` if the renderer
    /// broke off, which leaves it to the caller to finish the change.
    pub fn mutate<R>(
        &self,
        context: &str,
        change: impl FnOnce(&mut DocumentMutator<'_>) -> R,
    ) -> Option<R> {
        let mut document = self.document.borrow_mut();
        let changed = catch_stylo_panic(context, || change(&mut document.mutate()));
        if changed.is_none() {
            self.is_damaged.set(true);
        }
        changed
    }

    /// What is shown is about to look different.
    pub fn note_change(&self) {
        self.is_changed.set(true);
    }

    pub fn is_changed(&self) -> bool {
        self.is_changed.get()
    }

    /// Whether what is shown changed since the last call.
    pub fn take_changed(&self) -> bool {
        self.is_changed.take()
    }

    pub fn is_damaged(&self) -> bool {
        self.is_damaged.get()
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

    fn sweep_if_due(&self) {
        if self.released.borrow().len() >= self.next_sweep.get() {
            self.sweep();
        }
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
            self.is_rendered.get(),
        );
        for (old, new) in tree.iter().zip(copies) {
            let handle = source.take_handle(*old);
            self.move_handle(handle, new);
        }
        free(&mut source.document.borrow_mut(), &tree);
    }

    fn take_handle(&self, id: NodeId) -> Option<Rc<Handle>> {
        let mut handles = self.handles.borrow_mut();
        std::mem::take(handles.get_mut(slot(id))?).upgrade()
    }

    /// Has the handle stand for the node `id` of this document.
    fn move_handle(self: &Rc<Self>, handle: Option<Rc<Handle>>, id: NodeId) {
        let Some(handle) = handle else {
            return;
        };
        let mut handles = self.handles.borrow_mut();
        if handles.len() <= slot(id) {
            handles.resize_with(slot(id) + 1, Weak::new);
        }
        handles[slot(id)] = Rc::downgrade(&handle);
        handle.move_to(Place {
            store: Rc::clone(self),
            id,
        });
    }

    /// Moves everything to `next`, a document without nodes that can be drawn,
    /// and has styles and boxes follow the nodes from now on. The handles stay
    /// the same. Returns what has become of the ids.
    pub fn show(self: &Rc<Self>, mut next: BaseDocument) -> BTreeMap<NodeId, NodeId> {
        self.released.borrow_mut().clear();
        let mut document = self.document.borrow_mut();
        let (old_root, root) = (document.root_node().id, next.root_node().id);
        let shown = document.root_node().children.clone();
        let mut trees: Vec<NodeId> = Vec::new();
        for tree in loose_roots(&document) {
            let tree = whole_tree(&document, tree);
            if tree.iter().any(|id| self.has_handle(*id)) {
                trees.extend(tree);
            }
        }
        for id in &shown {
            trees.extend(whole_tree(&document, *id));
        }
        let copies = moves::copy(&document, &trees, &mut next, true);
        let mut moved: BTreeMap<_, _> = trees.into_iter().zip(copies).collect();
        moved.insert(old_root, root);

        let handles: Vec<_> = moved
            .iter()
            .map(|(old, new)| (self.take_handle(*old), *new))
            .collect();
        for (handle, new) in handles {
            self.move_handle(handle, new);
        }
        let modes = self.modes.take();
        let modes = modes
            .iter()
            .filter_map(|(id, mode)| Some((*moved.get(id)?, *mode)));
        self.modes.replace(modes.collect());
        *document = next;
        drop(document);
        self.is_rendered.set(true);
        self.is_damaged.set(false);
        self.note_change();

        // Their stylesheets and pictures are loaded as they come in
        let shown: Vec<_> = shown.iter().filter_map(|id| moved.get(id)).collect();
        let shown: Vec<_> = shown.into_iter().copied().collect();
        edit::put_into(self, root, 0, &shown);
        moved
    }
}
