//! `document.execCommand()`: pages use it to copy, and to edit in a way that
//! the user can undo.
//! <https://w3c.github.io/editing/docs/execCommand/>

use std::rc::Rc;

use crate::js_v8::navigator::user_activation;
use crate::js_v8::registry::NodeRegistry;
use crate::text_edit::{Action, Step, Way};

use super::actions::perform;
use super::events::Scope;
use super::field;
use super::keys::focused_field;

/// The command as the key that does the same. `value` is the text to insert.
fn action<'v>(name: &str, value: &'v str) -> Option<Action<'v>> {
    Some(match name.to_ascii_lowercase().as_str() {
        "copy" => Action::Copy,
        "cut" => Action::Cut,
        "paste" => Action::Paste,
        "selectall" => Action::SelectAll,
        "undo" => Action::Undo,
        "redo" => Action::Redo,
        "inserttext" => Action::Insert(value),
        "delete" => Action::Delete(Step::Character, Way::Back),
        "forwarddelete" => Action::Delete(Step::Character, Way::Forward),
        _ => return None,
    })
}

/// Whether Aurora knows the command and pages may use it. Pasting is for the
/// user alone: pages could read the clipboard with it.
pub(in crate::js_v8) fn is_supported(name: &str) -> bool {
    action(name, "").is_some_and(|action| action != Action::Paste)
}

/// Whether the command can do something now. Copying needs a click or a key
/// that is not long ago.
pub(in crate::js_v8) fn is_enabled(registry: &NodeRegistry, name: &str) -> bool {
    if !is_supported(name) {
        return false;
    }
    match action(name, "") {
        Some(Action::Copy | Action::Cut) => user_activation::is_transient(registry),
        Some(Action::Undo) => can_travel(registry, false),
        Some(Action::Redo) => can_travel(registry, true),
        Some(Action::SelectAll) => true,
        _ => focused_field(registry).is_some(),
    }
}

fn can_travel(registry: &NodeRegistry, redo: bool) -> bool {
    focused_field(registry)
        .is_some_and(|node| field::with(registry, &node, |field| field.history.can(redo)))
}

pub(in crate::js_v8) fn exec(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    name: &str,
    value: &str,
) -> bool {
    match action(name, value) {
        Some(action) if is_enabled(registry, name) => perform(scope, registry, action),
        _ => false,
    }
}
