//! What is in the page's text fields and what is selected there.
//! <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html>

use crate::blitz_document::{MASK, ShownText, masked};
use crate::dom::NodePtr;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation;
use crate::text_edit::TextEdit;

use super::history::History;
use super::{is_password, is_text_control};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Direction {
    #[default]
    None,
    Forward,
    Backward,
}

#[derive(Default)]
pub(super) struct TextField {
    pub(super) edit: TextEdit,
    pub(super) direction: Direction,
    /// Whether the value is its own: until script or the user changes it, it
    /// is what the markup says (the "dirty value flag").
    pub(super) dirty: bool,
    /// The value before the user changed it, until `change` tells the page.
    pub(super) before_change: Option<String>,
    pub(super) history: History,
}

impl TextField {
    /// The ends of the selection in order, and which one moves.
    pub(super) fn selection(&self) -> (usize, usize, Direction) {
        let range = self.edit.range();
        (range.start, range.end, self.direction)
    }

    /// The user selected from `anchor` to `focus`.
    pub(super) fn select(&mut self, anchor: usize, focus: usize) {
        self.edit.select(anchor, focus);
        self.direction = match anchor.cmp(&focus) {
            std::cmp::Ordering::Less => Direction::Forward,
            std::cmp::Ordering::Equal => Direction::None,
            std::cmp::Ordering::Greater => Direction::Backward,
        };
    }

    /// Script selected `start..end`.
    pub(super) fn select_range(&mut self, start: usize, end: usize, direction: Direction) {
        match direction {
            Direction::Backward => self.edit.select(end, start),
            _ => self.edit.select(start, end),
        }
        self.direction = direction;
    }
}

/// What the markup says is in the field.
fn default_value(node: &NodePtr) -> String {
    if node.is_tag("textarea") {
        return sanitized(node, mutation::collect_text(node));
    }
    sanitized(node, node.attribute("value").unwrap_or_default())
}

/// The value the field takes for `value`: a line break in a textarea is `\n`,
/// the other fields have none, and an address has no space around it.
/// <https://html.spec.whatwg.org/multipage/input.html#value-sanitization-algorithm>
fn sanitized(node: &NodePtr, value: String) -> String {
    if node.is_tag("textarea") {
        if value.contains('\r') {
            return value.replace("\r\n", "\n").replace('\r', "\n");
        }
        return value;
    }
    if !is_text_control(node) {
        return value;
    }
    let kind = node.attribute("type").unwrap_or_default();
    let line = if value.contains(['\r', '\n']) {
        value.replace(['\r', '\n'], "")
    } else {
        value
    };
    match kind.to_ascii_lowercase().as_str() {
        "url" | "email" => line.trim_ascii().to_owned(),
        _ => line,
    }
}

/// The value of an `<input>` of any type or of a `<textarea>`.
pub(in crate::js_v8) fn value(registry: &NodeRegistry, node: &NodePtr) -> String {
    let id = registry.register(node.clone());
    match registry.editing.fields.borrow().get(&id) {
        Some(field) if field.dirty => field.edit.text().to_owned(),
        _ => default_value(node),
    }
}

/// Looks at or changes the state of a field, which is current by then. Call
/// `show` after changes.
pub(super) fn with<R>(
    registry: &NodeRegistry,
    node: &NodePtr,
    work: impl FnOnce(&mut TextField) -> R,
) -> R {
    let id = registry.register(node.clone());
    let mut fields = registry.editing.fields.borrow_mut();
    let field = fields.entry(id).or_default();
    if !field.dirty {
        let value = default_value(node);
        if field.edit.text() != value {
            field.edit = TextEdit::new(value);
            field.edit.select(0, 0);
            field.direction = Direction::None;
        }
    }
    work(field)
}

/// Script gave the field a value. The caret goes behind a new one.
/// <https://html.spec.whatwg.org/multipage/input.html#dom-input-value-value>
pub(in crate::js_v8) fn set_value(registry: &NodeRegistry, node: &NodePtr, value: String) {
    let value = sanitized(node, value);
    with(registry, node, |field| {
        field.dirty = true;
        if field.edit.text() != value {
            field.edit = TextEdit::new(value);
            field.direction = Direction::None;
            field.history = History::default();
        }
    });
    show(registry, node);
    registry.mark_layout_dirty(node);
}

/// The field has the value from its markup again.
pub(in crate::js_v8) fn reset(registry: &NodeRegistry, node: &NodePtr) {
    let id = registry.register(node.clone());
    if registry.editing.fields.borrow_mut().remove(&id).is_some() && is_text_control(node) {
        show(registry, node);
        registry.mark_layout_dirty(node);
    }
}

/// The markup that a field's value comes from changed: an attribute of an
/// `<input>`, or the text in a `<textarea>`.
pub(in crate::js_v8) fn changed_in_markup(registry: &NodeRegistry, node: &NodePtr) {
    if !is_text_control(node) {
        return;
    }
    with(registry, node, |field| {
        // Another type can have other rules for the value.
        let value = sanitized(node, field.edit.text().to_owned());
        if value != field.edit.text() {
            let (anchor, focus) = (field.edit.anchor(), field.edit.focus());
            field.edit = TextEdit::new(value);
            field.edit.select(anchor, focus);
        }
    });
    show(registry, node);
}

/// Shows the field as it is now on the screen.
pub(in crate::js_v8) fn show(registry: &NodeRegistry, node: &NodePtr) {
    let Some(render) = registry.render_document() else {
        return;
    };
    let shown = with(registry, node, |field| {
        let edit = &field.edit;
        if is_password(node) {
            ShownText {
                text: masked(edit.text()),
                anchor: masked(&edit.text()[..edit.anchor()]).len(),
                focus: masked(&edit.text()[..edit.focus()]).len(),
            }
        } else {
            ShownText {
                text: edit.text().to_owned(),
                anchor: edit.anchor(),
                focus: edit.focus(),
            }
        }
    });
    render.borrow_mut().show_text_field(node, shown);
}

/// Shows all fields again, on a render document that is new.
pub(in crate::js_v8) fn show_all(registry: &NodeRegistry) {
    let ids: Vec<u32> = registry.editing.fields.borrow().keys().copied().collect();
    for id in ids {
        let node = registry.nodes.borrow().get(&id).cloned();
        if let Some(node) = node.filter(is_text_control) {
            show(registry, &node);
        }
    }
}

/// The offset in `text` of an offset in what the screen shows for it.
pub(super) fn unmasked_offset(node: &NodePtr, text: &str, shown: usize) -> usize {
    if !is_password(node) {
        return shown;
    }
    let characters = shown / MASK.len_utf8();
    text.char_indices()
        .nth(characters)
        .map_or(text.len(), |(at, _)| at)
}
