//! Authoritative DOM identity newtypes, closed change model, and narrow
//! [`RenderSink`] boundary separating logical DOM edits from mirror sync.

use std::rc::Rc;

use super::NodePtr;

/// Opaque identity of a logical DOM node within its owning document.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct DocumentNodeId(usize);

#[cfg_attr(not(test), allow(dead_code))]
impl DocumentNodeId {
    pub(crate) fn from_ptr(node: &NodePtr) -> Self {
        Self(Rc::as_ptr(node) as usize)
    }
}

/// Opaque identity of a JS wrapper handle inside a V8 `NodeRegistry`.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct WrapperId(u32);

#[cfg_attr(not(test), allow(dead_code))]
impl WrapperId {
    pub(crate) const fn new(raw: u32) -> Self {
        Self(raw)
    }

    pub(crate) const fn raw(self) -> u32 {
        self.0
    }
}

/// Generation-scoped handle to a node in a render projection (`BlitzDocument`).
/// Handles from a replaced snapshot fail validation instead of aliasing a new
/// node that happens to reuse the same slab slot.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct RenderNodeId<T = usize> {
    snapshot_generation: u64,
    raw: T,
}

#[cfg_attr(not(test), allow(dead_code))]
impl<T: Copy> RenderNodeId<T> {
    pub(crate) const fn new(snapshot_generation: u64, raw: T) -> Self {
        Self {
            snapshot_generation,
            raw,
        }
    }

    pub(crate) fn raw_if_current(self, current_generation: u64) -> Option<T> {
        (self.snapshot_generation == current_generation).then_some(self.raw)
    }
}

/// Logical DOM mutation error (pre-validation failure; tree remains unchanged).
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DomError {
    HierarchyRequest,
    NotFound,
    NotSupported,
}

/// Render-mirror synchronization error. Always separate from [`DomError`] so a
/// renderer failure schedules recovery without undoing a committed DOM change.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MirrorError {
    MissingMapping,
    SyncFailed,
    StaleRenderHandle,
}

/// Closed set of committed logical DOM mutations produced by `dom::edit`.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone)]
pub(crate) enum DomChange {
    ChildInserted {
        parent: NodePtr,
        child: NodePtr,
        reference_child: Option<NodePtr>,
        previous_parent: Option<NodePtr>,
    },
    ChildRemoved {
        parent: NodePtr,
        child: NodePtr,
    },
    ChildrenReplaced {
        parent: NodePtr,
        removed: Vec<NodePtr>,
        inserted: Vec<NodePtr>,
    },
    AttributeSet {
        node: NodePtr,
        name: String,
        old_value: Option<String>,
        new_value: String,
    },
    AttributeRemoved {
        node: NodePtr,
        name: String,
        old_value: Option<String>,
    },
    TextChanged {
        node: NodePtr,
        old_value: String,
        new_value: String,
    },
}

/// Ordered list of committed changes emitted by one atomic DOM edit.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Default, Clone)]
pub(crate) struct ChangeSet {
    changes: Vec<DomChange>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl ChangeSet {
    pub(crate) fn new() -> Self {
        Self {
            changes: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, change: DomChange) {
        self.changes.push(change);
    }

    pub(crate) fn changes(&self) -> &[DomChange] {
        &self.changes
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }
}

/// Narrow sink consuming committed DOM changes for a render projection or test
/// double without exposing V8 handles, GPU state, or layout internals.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) trait RenderSink {
    fn apply_change(&mut self, change: &DomChange) -> Result<(), MirrorError>;

    fn apply_change_set(&mut self, set: &ChangeSet) -> Result<(), MirrorError> {
        for change in set.changes() {
            self.apply_change(change)?;
        }
        Ok(())
    }
}
