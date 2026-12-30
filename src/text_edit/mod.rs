//! Text with a caret in it: what a text field and the address panel edit.
//!
//! Positions are byte offsets that always lie between characters. The caret
//! is the `focus`; the selection reaches from there to the `anchor`.

mod action;
mod units;

#[cfg(test)]
mod tests;

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

pub(crate) use action::{Action, is_chord, typed};
pub(crate) use units::{byte_offset, utf16_offset};

/// How far one press of a key goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Character,
    Word,
    /// To the end of the line, as the text has them: wrapping isn't known here.
    Line,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    Back,
    Forward,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TextEdit {
    text: String,
    anchor: usize,
    focus: usize,
}

impl TextEdit {
    /// `text` with the caret behind it.
    pub(crate) fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let end = text.len();
        Self {
            text,
            anchor: end,
            focus: end,
        }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn anchor(&self) -> usize {
        self.anchor
    }

    /// Where the caret is.
    pub(crate) fn focus(&self) -> usize {
        self.focus
    }

    pub(crate) fn range(&self) -> Range<usize> {
        self.anchor.min(self.focus)..self.anchor.max(self.focus)
    }

    pub(crate) fn selected(&self) -> &str {
        &self.text[self.range()]
    }

    /// Selects from `anchor` to `focus`, or as far as there is text.
    pub(crate) fn select(&mut self, anchor: usize, focus: usize) {
        self.anchor = self.text.floor_char_boundary(anchor);
        self.focus = self.text.floor_char_boundary(focus);
    }

    pub(crate) fn select_all(&mut self) {
        self.select(0, self.text.len());
    }

    /// Moves the caret to `focus`; the anchor stays when the selection is
    /// to be `extend`ed.
    pub(crate) fn go_to(&mut self, focus: usize, extend: bool) {
        self.select(if extend { self.anchor } else { focus }, focus);
    }

    /// Moves the caret one step. Without `extend`, a selection collapses to
    /// the end the step points at instead of being left.
    pub(crate) fn step(&mut self, step: Step, way: Way, extend: bool) {
        let range = self.range();
        let target = match (step, way) {
            (Step::Character, Way::Back) if !extend && !range.is_empty() => range.start,
            (Step::Character, Way::Forward) if !extend && !range.is_empty() => range.end,
            _ => self.target(step, way),
        };
        self.go_to(target, extend);
    }

    /// Puts `text` in place of `range`, with the caret behind it.
    pub(crate) fn replace(&mut self, range: Range<usize>, text: &str) {
        self.text.replace_range(range.clone(), text);
        self.go_to(range.start + text.len(), false);
    }

    /// What Backspace (`Way::Back`) or Delete removes: the selection, or one
    /// step from the caret.
    pub(crate) fn deletion(&self, step: Step, way: Way) -> Range<usize> {
        let range = self.range();
        if !range.is_empty() {
            return range;
        }
        match (step, way) {
            (Step::Character, Way::Back) => self.before_backspace()..self.focus,
            (_, Way::Back) => self.target(step, way)..self.focus,
            (_, Way::Forward) => self.focus..self.target(step, way),
        }
    }

    /// The line at `offset`, without its line break.
    pub(crate) fn line_at(&self, offset: usize) -> Range<usize> {
        let start = self.text[..offset].rfind('\n').map_or(0, |at| at + 1);
        let end = self.text[offset..].find('\n');
        start..end.map_or(self.text.len(), |length| offset + length)
    }

    /// Where one step from the caret leads.
    fn target(&self, step: Step, way: Way) -> usize {
        let (before, after) = self.text.split_at(self.focus);
        match (step, way) {
            (Step::Character, Way::Back) => {
                self.focus - before.graphemes(true).next_back().map_or(0, str::len)
            }
            (Step::Character, Way::Forward) => {
                self.focus + after.graphemes(true).next().map_or(0, str::len)
            }
            (Step::Word, Way::Back) => before
                .split_word_bound_indices()
                .rev()
                .find(|(_, word)| is_word(word))
                .map_or(0, |(start, _)| start),
            (Step::Word, Way::Forward) => after
                .split_word_bound_indices()
                .find(|(_, word)| is_word(word))
                .map_or(self.text.len(), |(start, word)| {
                    self.focus + start + word.len()
                }),
            (Step::Line, Way::Back) => self.line_at(self.focus).start,
            (Step::Line, Way::Forward) => self.line_at(self.focus).end,
            (Step::All, Way::Back) => 0,
            (Step::All, Way::Forward) => self.text.len(),
        }
    }

    /// Where Backspace starts to delete. It takes back an accent before the
    /// letter under it, but an emoji and a line break as a whole.
    fn before_backspace(&self) -> usize {
        let before = &self.text[..self.focus];
        let Some(last) = before.graphemes(true).next_back() else {
            return 0;
        };
        let whole = last == "\r\n" || last.chars().any(joins_emoji);
        let removed = match last.chars().next_back() {
            Some(last) if !whole => last.len_utf8(),
            _ => last.len(),
        };
        self.focus - removed
    }
}

fn is_word(segment: &str) -> bool {
    segment.chars().any(char::is_alphanumeric)
}

/// Characters that make one emoji out of several: the joiner, the variation
/// selector, the keycap, skin tones, and the letters of flags.
fn joins_emoji(c: char) -> bool {
    matches!(c, '\u{200D}' | '\u{FE0F}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{1F1E6}'..='\u{1F1FF}')
}
