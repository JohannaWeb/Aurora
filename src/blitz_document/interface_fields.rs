//! Text fields of the browser's own interface, found by their `id`: its
//! documents have no DOM behind them.

use crate::text_edit::TextEdit;

use super::{BlitzDocument, ShownText};

impl BlitzDocument {
    /// Gives the field the focus and shows what is typed in it.
    pub(crate) fn edit_element(&mut self, id: &str, typed: &TextEdit) {
        let Some(field) = self.inner().get_element_by_id(id) else {
            return;
        };
        if self.inner().get_focussed_node_id() != Some(field) {
            self.inner_mut().set_focus_to(field);
            self.needs_resolve = true;
        }
        let shown = ShownText {
            text: typed.text().to_owned(),
            anchor: typed.anchor(),
            focus: typed.focus(),
        };
        self.show_in_field(field, shown);
    }

    /// The pointer went down on the field, see [`Self::press_text_field`].
    pub(crate) fn press_element(
        &mut self,
        id: &str,
        point: (f32, f32),
        clicks: u32,
        extend: bool,
    ) -> Option<(usize, usize)> {
        let field = self.inner().get_element_by_id(id)?;
        self.press_field(field, point, clicks, extend)
    }

    /// The pointer moved since, see [`Self::drag_in_text_field`].
    pub(crate) fn drag_in_element(
        &mut self,
        id: &str,
        point: (f32, f32),
    ) -> Option<(usize, usize)> {
        let field = self.inner().get_element_by_id(id)?;
        self.drag_in_field(field, point)
    }
}
