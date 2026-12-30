//! Copying, cutting and pasting: the page's events, then the default.
//! <https://w3c.github.io/clipboard-apis/>

use std::rc::Rc;

use crate::clipboard;
use crate::dom::NodePtr;
use crate::js_v8::dom_impl::{body_or_root, dispatch_trusted_event};
use crate::js_v8::registry::NodeRegistry;

use super::events::{Scope, init};
use super::{actions, data_transfer, field, is_mutable, is_password, keys};

const TEXT: &str = "text/plain";

/// The user wants to copy or cut what is selected. Returns whether something
/// went to the clipboard.
pub(super) fn copy(scope: Scope, registry: &Rc<NodeRegistry>, cut: bool) -> bool {
    let kind = if cut { "cut" } else { "copy" };
    let Some(data) = data_transfer::create(scope, &[], false) else {
        return false;
    };
    if !fire(scope, registry, kind, data) {
        // The page has put there what it wants to be copied.
        let written = data_transfer::get(scope, data, TEXT);
        let any = written.is_some();
        written.into_iter().for_each(clipboard::write_text);
        return any;
    }
    let field = keys::focused_field(registry);
    let selected = |node| field::with(registry, node, |field| field.edit.selected().to_owned());
    let selected = field.as_ref().map(selected).unwrap_or_default();
    let Some(node) = field.filter(|_| !selected.is_empty()) else {
        return !cut && copy_from_page(registry);
    };
    if is_password(&node) || (cut && !is_mutable(&node)) {
        return false;
    }
    clipboard::write_text(selected);
    if cut {
        actions::replace_selection(scope, registry, &node, ("deleteByCut", None), "");
    }
    true
}

fn copy_from_page(registry: &NodeRegistry) -> bool {
    let render = registry.render_document();
    let selected = render.and_then(|render| render.borrow().selected_page_text());
    let any = selected.is_some();
    selected.into_iter().for_each(clipboard::write_text);
    any
}

/// The user wants to paste. Returns whether text came in.
pub(super) fn paste(scope: Scope, registry: &Rc<NodeRegistry>) -> bool {
    let text = clipboard::read_text();
    let entries: Vec<(&str, &str)> = text.iter().map(|text| (TEXT, text.as_str())).collect();
    let Some(data) = data_transfer::create(scope, &entries, true) else {
        return false;
    };
    if !fire(scope, registry, "paste", data) {
        return false;
    }
    let (Some(node), Some(text)) = (keys::focused_field(registry), text) else {
        return false;
    };
    let text = pasted(&node, &text);
    let input = ("insertFromPaste", Some(text.as_str()));
    actions::replace_selection(scope, registry, &node, input, &text)
}

/// The clipboard's text as it goes into the field, where one line may be all
/// there is room for.
fn pasted(node: &NodePtr, text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if node.is_tag("textarea") {
        return text;
    }
    text.trim_end_matches('\n').replace('\n', " ")
}

/// Fires the `ClipboardEvent` and returns whether the default is to happen.
fn fire(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    kind: &str,
    data: v8::Local<'_, v8::Object>,
) -> bool {
    let focused = registry.focused.borrow().clone();
    let Some(target) = focused.or_else(|| body_or_root(registry)) else {
        return true;
    };
    let data = v8::Local::new(scope, data);
    let yes = v8::Boolean::new(scope, true).into();
    let init = init(
        scope,
        &[
            ("bubbles", yes),
            ("cancelable", yes),
            ("composed", yes),
            ("clipboardData", data.into()),
        ],
    );
    dispatch_trusted_event(scope, registry, &target, "ClipboardEvent", kind, init)
}
