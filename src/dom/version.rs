//! Counts changes to any tree of this thread, so that what was collected from
//! one can be kept until something changes.

use std::cell::Cell;

thread_local! {
    static TREE: Cell<u64> = const { Cell::new(0) };
    static ATTRIBUTES: Cell<u64> = const { Cell::new(0) };
}

/// To be called when a list of children changes.
pub(super) fn tree_changed() {
    TREE.set(TREE.get() + 1);
}

/// To be called when an element's attributes change.
pub(super) fn attributes_changed() {
    ATTRIBUTES.set(ATTRIBUTES.get() + 1);
}

/// Changes with every tree, and with the attributes of the elements in them
/// if those matter.
pub(crate) fn version(with_attributes: bool) -> u64 {
    TREE.get() + if with_attributes { ATTRIBUTES.get() } else { 0 }
}
