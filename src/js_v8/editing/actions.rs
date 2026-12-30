//! What a key does in a text field, unless the page cancels it.

use std::ops::Range;
use std::rc::Rc;

use crate::blitz_document::LayoutMove;
use crate::dom::NodePtr;
use crate::js_engine::KeyInput;
use crate::js_v8::dom_impl::implicit_submission;
use crate::js_v8::registry::NodeRegistry;
use crate::text_edit::{Step, TextEdit, Way, byte_offset, utf16_offset};

use super::events::{Scope, commit_change, fire_input, selection_changed};
use super::keys::focused_field;
use super::{clipboard, field, is_mutable};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action<'k> {
    Insert(&'k str),
    Enter,
    Delete(Step, Way),
    Move {
        step: Step,
        way: Way,
        extend: bool,
    },
    /// To the line above or below.
    MoveLine {
        way: Way,
        extend: bool,
    },
    SelectAll,
    Copy,
    Cut,
    Paste,
    Undo,
    Redo,
}

/// Whether the key's modifiers make it a command instead of text. AltGr,
/// which some systems report as Ctrl+Alt, types characters.
pub(super) fn is_chord(key: &KeyInput) -> bool {
    let mac = cfg!(target_os = "macos");
    key.meta || if mac { key.ctrl } else { key.ctrl != key.alt }
}

/// The text the key types: control characters stand for what other keys do.
pub(super) fn typed(key: &KeyInput) -> Option<&str> {
    key.text
        .as_deref()
        .filter(|text| !text.is_empty() && !text.contains(char::is_control) && !is_chord(key))
}

impl<'k> Action<'k> {
    pub(super) fn of(key: &'k KeyInput) -> Option<Self> {
        let mac = cfg!(target_os = "macos");
        let command = if mac { key.meta } else { key.ctrl };
        let by_word = if mac { key.alt } else { key.ctrl };
        let step = if by_word { Step::Word } else { Step::Character };
        let edge = if command { Step::All } else { Step::Line };
        let extend = key.shift;
        let go = |step, way| Some(Self::Move { step, way, extend });
        match key.key.as_str() {
            "Enter" => Some(Self::Enter),
            "Backspace" => Some(Self::Delete(step, Way::Back)),
            "Insert" if key.shift => Some(Self::Paste),
            "Insert" if command => Some(Self::Copy),
            "Delete" if key.shift => Some(Self::Cut),
            "Delete" => Some(Self::Delete(step, Way::Forward)),
            "ArrowLeft" if mac && command => go(Step::Line, Way::Back),
            "ArrowRight" if mac && command => go(Step::Line, Way::Forward),
            "ArrowLeft" => go(step, Way::Back),
            "ArrowRight" => go(step, Way::Forward),
            "ArrowUp" => Some(Self::MoveLine {
                way: Way::Back,
                extend,
            }),
            "ArrowDown" => Some(Self::MoveLine {
                way: Way::Forward,
                extend,
            }),
            "Home" => go(edge, Way::Back),
            "End" => go(edge, Way::Forward),
            letter if command && !(key.alt && key.ctrl) => match letter.to_lowercase().as_str() {
                "a" => Some(Self::SelectAll),
                "c" if !key.shift => Some(Self::Copy),
                "x" if !key.shift => Some(Self::Cut),
                "v" => Some(Self::Paste),
                "z" if key.shift => Some(Self::Redo),
                "z" => Some(Self::Undo),
                "y" if !mac => Some(Self::Redo),
                _ => None,
            },
            _ => typed(key).map(Self::Insert),
        }
    }
}

/// Does what the key says, in the text field that has the focus. Copying and
/// pasting work without one, as the page may have its own use for them.
/// Returns whether anything came of it, as far as that is known.
pub(super) fn perform(scope: Scope, registry: &Rc<NodeRegistry>, action: Action<'_>) -> bool {
    match (action, focused_field(registry)) {
        (Action::Copy, _) => clipboard::copy(scope, registry, false),
        (Action::Cut, _) => clipboard::copy(scope, registry, true),
        (Action::Paste, _) => clipboard::paste(scope, registry),
        (_, None) => false,
        (Action::Insert(text), Some(node)) => {
            replace_selection(scope, registry, &node, ("insertText", Some(text)), text)
        }
        (Action::Enter, Some(node)) if node.is_tag("textarea") => {
            replace_selection(scope, registry, &node, ("insertLineBreak", None), "\n")
        }
        (Action::Enter, Some(node)) => {
            commit_change(scope, registry, &node);
            implicit_submission(scope, registry, &node);
            true
        }
        (Action::Delete(step, way), Some(node)) => delete(scope, registry, &node, step, way),
        (Action::Undo, Some(node)) => travel(scope, registry, &node, false),
        (Action::Redo, Some(node)) => travel(scope, registry, &node, true),
        (Action::SelectAll, Some(node)) => {
            move_caret(scope, registry, &node, TextEdit::select_all);
            true
        }
        (Action::Move { step, way, extend }, Some(node)) => {
            let wraps = node.is_tag("textarea") && step == Step::Line;
            if !(wraps && layout_move(scope, registry, &node, LayoutMove::LineEnd(way, extend))) {
                move_caret(scope, registry, &node, |edit| edit.step(step, way, extend));
            }
            true
        }
        (Action::MoveLine { way, extend }, Some(node)) => {
            let lines = node.is_tag("textarea");
            if !(lines && layout_move(scope, registry, &node, LayoutMove::Line(way, extend))) {
                move_caret(scope, registry, &node, |edit| {
                    edit.step(Step::All, way, extend);
                });
            }
            true
        }
    }
}

/// The user puts `text` where the caret is, or in place of what is selected.
/// `input` is what the page hears: the type of the edit and its data.
pub(super) fn replace_selection(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    input: (&str, Option<&str>),
    text: &str,
) -> bool {
    edit(scope, registry, node, input, &|edit| {
        let text = fitting(node, edit, text);
        let nothing = text.is_empty() && edit.range().is_empty();
        (!nothing).then(|| (edit.range(), text.to_owned()))
    })
}

/// As much of `text` as the field's `maxlength` lets the user add.
fn fitting<'t>(node: &NodePtr, edit: &TextEdit, text: &'t str) -> &'t str {
    let Some(limit) = node
        .attribute("maxlength")
        .and_then(|limit| limit.trim().parse::<usize>().ok())
    else {
        return text;
    };
    let units = |text: &str| utf16_offset(text, text.len());
    let kept = units(edit.text()) - units(edit.selected());
    &text[..byte_offset(text, limit.saturating_sub(kept))]
}

fn delete(scope: Scope, registry: &Rc<NodeRegistry>, node: &NodePtr, step: Step, way: Way) -> bool {
    let selected = field::with(registry, node, |field| !field.edit.range().is_empty());
    let input_type = match (step, way) {
        (Step::Word, Way::Back) if !selected => "deleteWordBackward",
        (Step::Word, Way::Forward) if !selected => "deleteWordForward",
        (_, Way::Back) => "deleteContentBackward",
        (_, Way::Forward) => "deleteContentForward",
    };
    edit(scope, registry, node, (input_type, None), &|edit| {
        let range = edit.deletion(step, way);
        (!range.is_empty()).then(|| (range, String::new()))
    })
}

/// A range of the text and what comes there.
type Replacement = (Range<usize>, String);

/// One change of the user's: `change` says which range of the text becomes
/// what, or `None` if there is nothing to do. The page can cancel it before
/// and hears about it afterwards. Returns whether the text changed.
fn edit(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    input: (&str, Option<&str>),
    change: &dyn Fn(&TextEdit) -> Option<Replacement>,
) -> bool {
    let possible = field::with(registry, node, |field| change(&field.edit).is_some());
    if !possible || !is_mutable(node) || !fire_input(scope, registry, node, "beforeinput", input) {
        return false;
    }
    let typed = input.0 == "insertText";
    // Again, as the page's handlers can have changed the field.
    let changed = field::with(registry, node, |field| {
        let Some((range, text)) = change(&field.edit) else {
            return false;
        };
        let before = field.edit.text().to_owned();
        field.before_change.get_or_insert(before);
        field.history.before(&field.edit, typed);
        field.edit.replace(range, &text);
        field.history.after(&field.edit, typed);
        field.direction = field::Direction::None;
        field.dirty = true;
        true
    });
    if changed {
        finish(scope, registry, node, input);
    }
    changed
}

/// Shows a change of the user's and tells the page about it.
fn finish(scope: Scope, registry: &Rc<NodeRegistry>, node: &NodePtr, input: (&str, Option<&str>)) {
    field::show(registry, node);
    registry.mark_layout_dirty(node);
    fire_input(scope, registry, node, "input", input);
    selection_changed(scope, registry, node, false);
}

/// Undoes the user's last change, or does it again.
fn travel(scope: Scope, registry: &Rc<NodeRegistry>, node: &NodePtr, redo: bool) -> bool {
    let input = if redo { "historyRedo" } else { "historyUndo" };
    let possible = field::with(registry, node, |field| field.history.can(redo));
    if !possible
        || !is_mutable(node)
        || !fire_input(scope, registry, node, "beforeinput", (input, None))
    {
        return false;
    }
    let changed = field::with(registry, node, |field| {
        let history = &mut field.history;
        let there = if redo {
            history.redo(&field.edit)
        } else {
            history.undo(&field.edit)
        };
        let Some(there) = there else { return false };
        let before = std::mem::replace(&mut field.edit, there);
        field.before_change.get_or_insert(before.text().to_owned());
        field.direction = field::Direction::None;
        field.dirty = true;
        true
    });
    if changed {
        finish(scope, registry, node, (input, None));
    }
    changed
}

/// Moves the caret by the text alone.
fn move_caret(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    change: impl FnOnce(&mut TextEdit),
) {
    let (anchor, focus) = field::with(registry, node, |field| {
        let mut edit = field.edit.clone();
        change(&mut edit);
        (edit.anchor(), edit.focus())
    });
    select(scope, registry, node, anchor, focus);
}

/// Moves the caret by the layout. Returns false for a field without one.
fn layout_move(scope: Scope, registry: &Rc<NodeRegistry>, node: &NodePtr, to: LayoutMove) -> bool {
    let Some(render) = registry.render_document() else {
        return false;
    };
    field::show(registry, node);
    let ends = render.borrow_mut().move_caret(node, to);
    if let Some((anchor, focus)) = ends {
        select(scope, registry, node, anchor, focus);
    }
    ends.is_some()
}

/// The user selects from `anchor` to `focus`.
pub(super) fn select(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    anchor: usize,
    focus: usize,
) {
    let changed = field::with(registry, node, |field| {
        let before = (field.edit.anchor(), field.edit.focus());
        field.select(anchor, focus);
        before != (field.edit.anchor(), field.edit.focus())
    });
    field::show(registry, node);
    if changed {
        selection_changed(scope, registry, node, false);
    }
}
