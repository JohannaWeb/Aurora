//! Text fields on the screen. Blitz lays out and paints a field's text with
//! an editor of its own, made when the field gets its first box. What is in
//! the field and where its caret is comes from outside (`show_text_field`);
//! the editor adds what only layout knows: which character is under the
//! pointer, and what is on the line above.

use blitz_dom::NodeId;

use crate::dom::NodePtr;
use crate::text_edit::Way;

use super::BlitzDocument;

/// What a field shows. The selection's ends are byte offsets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ShownText {
    pub(crate) text: String,
    pub(crate) anchor: usize,
    pub(crate) focus: usize,
}

/// What stands for each character of a password.
pub(crate) const MASK: char = '•';

/// A password as the screen shows it.
pub(crate) fn masked(password: &str) -> String {
    password.chars().map(|_| MASK).collect()
}

/// The pointer in a field whose text is being selected.
#[derive(Clone, Copy, Debug)]
pub(super) struct FieldDrag {
    field: NodeId,
    /// Where the field's text starts, in the document.
    origin: (f32, f32),
}

/// The ends of a selection, anchor and focus.
type Ends = (usize, usize);

/// What moves the caret by the text's layout. With `extend` the selection's
/// anchor stays.
#[derive(Clone, Copy, Debug)]
pub(crate) enum LayoutMove {
    /// A line up or down, in the same column.
    Line(Way, /* extend */ bool),
    /// To the start or the end of the line, as it is wrapped.
    LineEnd(Way, /* extend */ bool),
}

#[derive(Clone, Copy, Debug)]
enum Motion {
    Layout(LayoutMove),
    Press {
        point: (f32, f32),
        clicks: u32,
        extend: bool,
    },
    Drag((f32, f32)),
}

impl BlitzDocument {
    /// Shows a text field's value and selection from now on.
    pub(crate) fn show_text_field(&mut self, node: &NodePtr, shown: ShownText) {
        if let Some(id) = self.blitz_node_id_for_dom(node) {
            self.show_in_field(id, shown);
        }
    }

    pub(super) fn show_in_field(&mut self, id: NodeId, shown: ShownText) {
        self.shown_fields.insert(id, shown);
        if self.update_shown_field(id) {
            self.needs_resolve = true;
        }
    }

    /// Brings the editors up to date after a layout, which makes them, and
    /// after which one may hold what the page's markup says instead.
    pub(super) fn update_shown_fields(&mut self) {
        let document = self.page.document();
        self.shown_fields
            .retain(|id, _| document.get_node(*id).is_some());
        drop(document);
        let ids: Vec<NodeId> = self.shown_fields.keys().copied().collect();
        for id in ids {
            self.update_shown_field(id);
        }
    }

    /// Returns whether the field's editor had to change.
    fn update_shown_field(&mut self, id: NodeId) -> bool {
        let Some(shown) = self.shown_fields.get(&id).cloned() else {
            return false;
        };
        let mut changed = false;
        self.inner_mut().with_text_input(id, |mut driver| {
            if driver.editor.text() != shown.text.as_str() {
                driver.editor.set_text(&shown.text);
                changed = true;
            }
            let selection = driver.editor.raw_selection();
            let ends = (selection.anchor().index(), selection.focus().index());
            if changed || ends != (shown.anchor, shown.focus) {
                driver.select_byte_range(shown.anchor, shown.focus);
                changed = true;
            }
        });
        if changed {
            self.reveal_caret(id);
        }
        changed
    }

    /// Scrolls the text inside the field so that the caret can be seen.
    fn reveal_caret(&mut self, id: NodeId) {
        let mut document = self.inner_mut();
        let Some(node) = document.get_node_mut(id) else {
            return;
        };
        let layout = node.final_layout();
        let (width, height) = (layout.content_box_width(), layout.content_box_height());
        if let Some(input) = node
            .element_data_mut()
            .and_then(|element| element.text_input_data_mut())
        {
            input.clamp_scroll_offset(width, height);
        }
    }

    /// The pointer went down on a field, at a point of the viewport: puts
    /// the caret there, or selects the word (`clicks` 2) or the line (3).
    /// `None` if that point isn't in the field's box.
    pub(crate) fn press_text_field(
        &mut self,
        node: &NodePtr,
        point: (f32, f32),
        clicks: u32,
        extend: bool,
    ) -> Option<Ends> {
        // First, because it may give the nodes other ids
        self.ensure_resolved();
        let id = self.blitz_node_id_for_dom(node)?;
        self.press_field(id, point, clicks, extend)
    }

    pub(super) fn press_field(
        &mut self,
        id: NodeId,
        point: (f32, f32),
        clicks: u32,
        extend: bool,
    ) -> Option<Ends> {
        self.field_drag = None;
        self.ensure_resolved();
        let (x, y) = self.in_document(point);
        let document = self.page.document();
        let hit = document.hit(x, y).filter(|hit| hit.node_id == id)?;
        let field = document.get_node(id)?;
        let input = field.element_data()?.text_input_data()?;
        let layout = field.final_layout();
        let (mut left, mut top) = (
            layout.border.left + layout.padding.left,
            layout.border.top + layout.padding.top + field.text_input_v_centering_offset() as f32,
        );
        if input.is_multiline {
            top -= input.scroll_offset;
        } else {
            left -= input.scroll_offset;
        }
        let point = (hit.x - left, hit.y - top);
        drop(document);
        self.field_drag = Some(FieldDrag {
            field: id,
            origin: (x - point.0, y - point.1),
        });
        self.move_in_field(
            id,
            Motion::Press {
                point,
                clicks,
                extend,
            },
        )
    }

    /// The pointer that went down on a field moved to a point of the
    /// viewport, in the field or not: selects up to there.
    pub(crate) fn drag_in_text_field(&mut self, node: &NodePtr, point: (f32, f32)) -> Option<Ends> {
        let id = self.blitz_node_id_for_dom(node)?;
        self.drag_in_field(id, point)
    }

    pub(super) fn drag_in_field(&mut self, id: NodeId, point: (f32, f32)) -> Option<Ends> {
        let drag = self.field_drag?;
        if drag.field != id {
            return None;
        }
        let (x, y) = self.in_document(point);
        let point = (x - drag.origin.0, y - drag.origin.1);
        self.move_in_field(id, Motion::Drag(point))
    }

    pub(super) fn in_document(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let scroll = self.inner().viewport_scroll();
        (x + scroll.x as f32, y + scroll.y as f32)
    }

    /// Moves the caret of a field that is on the screen and returns the
    /// selection then.
    pub(crate) fn move_caret(&mut self, node: &NodePtr, to: LayoutMove) -> Option<Ends> {
        let id = self.blitz_node_id_for_dom(node)?;
        self.move_in_field(id, Motion::Layout(to))
    }

    fn move_in_field(&mut self, id: NodeId, motion: Motion) -> Option<Ends> {
        let mut ends = None;
        self.inner_mut().with_text_input(id, |mut driver| {
            driver.refresh_layout();
            let scale = driver.editor.get_scale();
            match motion {
                Motion::Layout(LayoutMove::Line(Way::Back, false)) => driver.move_up(),
                Motion::Layout(LayoutMove::Line(Way::Back, true)) => driver.select_up(),
                Motion::Layout(LayoutMove::Line(Way::Forward, false)) => driver.move_down(),
                Motion::Layout(LayoutMove::Line(Way::Forward, true)) => driver.select_down(),
                Motion::Layout(LayoutMove::LineEnd(Way::Back, false)) => {
                    driver.move_to_line_start();
                }
                Motion::Layout(LayoutMove::LineEnd(Way::Back, true)) => {
                    driver.select_to_line_start();
                }
                Motion::Layout(LayoutMove::LineEnd(Way::Forward, false)) => {
                    driver.move_to_line_end();
                }
                Motion::Layout(LayoutMove::LineEnd(Way::Forward, true)) => {
                    driver.select_to_line_end();
                }
                Motion::Press {
                    point: (x, y),
                    clicks,
                    extend,
                } => {
                    let (x, y) = (x * scale, y * scale);
                    match clicks {
                        0 | 1 if extend => driver.shift_click_extension(x, y),
                        0 | 1 => driver.move_to_point(x, y),
                        2 => driver.select_word_at_point(x, y),
                        _ => driver.select_hard_line_at_point(x, y),
                    }
                }
                Motion::Drag((x, y)) => driver.extend_selection_to_point(x * scale, y * scale),
            }
            let selection = driver.editor.raw_selection();
            ends = Some((selection.anchor().index(), selection.focus().index()));
        });
        let (anchor, focus) = ends?;
        if let Some(shown) = self.shown_fields.get_mut(&id) {
            (shown.anchor, shown.focus) = (anchor, focus);
        }
        self.reveal_caret(id);
        self.needs_resolve = true;
        ends
    }
}
