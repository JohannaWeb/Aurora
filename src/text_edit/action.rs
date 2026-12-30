//! The keys of text fields, the same in pages and in the browser itself.

use super::{Step, Way};
use crate::js_engine::KeyInput;

/// What a key does with text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action<'k> {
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
pub(crate) fn is_chord(key: &KeyInput) -> bool {
    let mac = cfg!(target_os = "macos");
    key.meta || if mac { key.ctrl } else { key.ctrl != key.alt }
}

/// The text the key types: control characters stand for what other keys do.
pub(crate) fn typed(key: &KeyInput) -> Option<&str> {
    key.text
        .as_deref()
        .filter(|text| !text.is_empty() && !text.contains(char::is_control) && !is_chord(key))
}

impl<'k> Action<'k> {
    pub(crate) fn of(key: &'k KeyInput) -> Option<Self> {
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
