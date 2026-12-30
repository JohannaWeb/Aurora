//! Editing text in the page: what keys and the mouse do in text fields, and
//! what script sees and changes of it.

mod actions;
mod clipboard;
pub(super) mod commands;
mod data_transfer;
mod events;
mod field;
mod history;
mod keys;
mod pointer;
pub(super) mod selection;

pub(super) use data_transfer::install;
pub(super) use events::commit_change;
pub(super) use field::{changed_in_markup, reset, set_value, show, show_all, value};
pub(super) use keys::dispatch_key;
pub(super) use pointer::{drag, press};

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use crate::dom::NodePtr;
use crate::js_v8::form_associated::is_actually_disabled;

/// What a page keeps for editing.
#[derive(Default)]
pub(super) struct State {
    /// The fields somebody typed in, focused or changed, by node id.
    fields: RefCell<BTreeMap<u32, field::TextField>>,
    /// Events that wait in a task: the node's id and the type.
    queued: RefCell<BTreeSet<(u32, &'static str)>>,
    dragged: RefCell<Dragged>,
}

/// Where the mouse went down and is still held.
#[derive(Clone, Default)]
enum Dragged {
    #[default]
    Nothing,
    Field(NodePtr),
    /// In text of the page.
    Page,
}

/// `<input>` types whose value is edited as text, plus `<textarea>`.
pub(super) fn is_text_control(node: &NodePtr) -> bool {
    if !node.is_tag("input") {
        return node.is_tag("textarea");
    }
    let kind = node.attribute("type").unwrap_or_default();
    let kind = kind.to_ascii_lowercase();
    !matches!(
        kind.as_str(),
        "hidden"
            | "checkbox"
            | "radio"
            | "file"
            | "submit"
            | "image"
            | "reset"
            | "button"
            | "color"
            | "range"
            | "date"
            | "month"
            | "week"
            | "time"
            | "datetime-local"
    )
}

/// Whether the user can change what is in the text field `node`.
fn is_mutable(node: &NodePtr) -> bool {
    !node.has_attribute("readonly") && !is_actually_disabled(node)
}

fn is_password(node: &NodePtr) -> bool {
    let kind = node.attribute("type").unwrap_or_default();
    node.is_tag("input") && kind.eq_ignore_ascii_case("password")
}
