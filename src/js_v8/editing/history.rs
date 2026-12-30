//! Undo and redo in a text field.

use crate::text_edit::TextEdit;

/// How many steps back the user can go.
const LIMIT: usize = 200;

#[derive(Default)]
pub(super) struct History {
    undo: Vec<TextEdit>,
    redo: Vec<TextEdit>,
    /// Where the caret was after a letter was typed; one typed there next is
    /// undone together with it.
    typing: Option<usize>,
}

impl History {
    /// The user is about to change `edit`; `typed` if by typing a letter.
    pub(super) fn before(&mut self, edit: &TextEdit, typed: bool) {
        self.redo.clear();
        let continues = typed && edit.range().is_empty() && self.typing == Some(edit.focus());
        if !continues {
            if self.undo.len() == LIMIT {
                self.undo.remove(0);
            }
            self.undo.push(edit.clone());
        }
    }

    pub(super) fn after(&mut self, edit: &TextEdit, typed: bool) {
        self.typing = typed.then(|| edit.focus());
    }

    pub(super) fn undo(&mut self, edit: &TextEdit) -> Option<TextEdit> {
        let previous = self.undo.pop()?;
        self.redo.push(edit.clone());
        self.typing = None;
        Some(previous)
    }

    pub(super) fn redo(&mut self, edit: &TextEdit) -> Option<TextEdit> {
        let next = self.redo.pop()?;
        self.undo.push(edit.clone());
        self.typing = None;
        Some(next)
    }

    pub(super) fn can(&self, redo: bool) -> bool {
        !(if redo { &self.redo } else { &self.undo }).is_empty()
    }
}
