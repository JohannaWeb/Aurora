//! Selecting the text of a page with the mouse, to copy it.

use blitz_dom::NodeId;
use markup5ever::local_name;
use style::values::computed::UserSelect;
use unicode_segmentation::UnicodeSegmentation;

use super::BlitzDocument;

impl BlitzDocument {
    /// The pointer went down at a point of the viewport: takes the selection
    /// away and starts a new one, with the word (`clicks` 2) or the block (3)
    /// that is there. With `extend` the selection grows to there instead.
    /// Returns whether text can be selected from there on.
    pub(crate) fn press_page_text(&mut self, point: (f32, f32), clicks: u32, extend: bool) -> bool {
        self.ensure_resolved();
        if extend && self.inner.has_text_selection() {
            return self.drag_page_text(point);
        }
        self.clear_page_selection();
        let (x, y) = self.in_document(point);
        let Some(hit) = self.inner.hit(x, y) else {
            return false;
        };
        if !self.is_selectable(hit.node_id) {
            return false;
        }
        let Some((block, offset)) = self.inner.find_text_position(x, y) else {
            return false;
        };
        let text = self.block_text(block).unwrap_or_default();
        let (from, to) = match clicks {
            0 | 1 => (offset, offset),
            2 => word_at(text, offset),
            _ => (0, text.len()),
        };
        self.inner.set_text_selection(block, from, block, to);
        self.needs_resolve = true;
        true
    }

    /// The pointer moved to a point of the viewport since: selects up to the
    /// text there. Returns whether there is any.
    pub(crate) fn drag_page_text(&mut self, point: (f32, f32)) -> bool {
        let (x, y) = self.in_document(point);
        let extended = self.inner.extend_text_selection_to_point(x, y);
        self.needs_resolve |= extended;
        extended
    }

    pub(crate) fn clear_page_selection(&mut self) {
        self.needs_resolve |= self.inner.has_text_selection();
        self.inner.clear_text_selection();
    }

    /// Selects all text of the page. Returns whether there is any.
    pub(crate) fn select_page_text(&mut self) -> bool {
        self.ensure_resolved();
        let mut blocks = Vec::new();
        self.collect_blocks(self.inner.root_element().id, &mut blocks);
        let (Some(&first), Some(&last)) = (blocks.first(), blocks.last()) else {
            return false;
        };
        let end = self.block_text(last).map_or(0, str::len);
        self.inner.set_text_selection(first, 0, last, end);
        self.needs_resolve = true;
        true
    }

    /// The selected text, with a line for each block of text.
    pub(crate) fn selected_page_text(&self) -> Option<String> {
        let ranges = self.inner.get_text_selection_ranges();
        let lines: Vec<String> = ranges
            .into_iter()
            .filter_map(|(block, start, end)| {
                let text = self.block_text(block)?.get(start..end)?;
                // Boxes in the text, such as images, have a character there.
                Some(text.replace(blitz_dom::node::INLINE_BOX_CHAR, ""))
            })
            .filter(|line| !line.trim().is_empty())
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    fn block_text(&self, block: NodeId) -> Option<&str> {
        let element = self.inner.get_node(block)?.element_data()?;
        Some(&element.inline_layout_data.as_ref()?.text)
    }

    /// The blocks that have text of their own, in the order they are shown.
    fn collect_blocks(&self, id: NodeId, blocks: &mut Vec<NodeId>) {
        let Some(node) = self.inner.get_node(id) else {
            return;
        };
        if self.block_text(id).is_some_and(|text| !text.is_empty()) {
            return blocks.push(id);
        }
        for &child in node.layout_children.borrow().iter().flatten() {
            self.collect_blocks(child, blocks);
        }
    }

    /// Not the text of links and buttons, which are there to be pressed, and
    /// not what the page excludes with `user-select`.
    fn is_selectable(&self, id: NodeId) -> bool {
        let mut decided = false;
        let mut next = Some(id);
        while let Some(node) = next.and_then(|id| self.inner.get_node(id)) {
            if let Some(element) = node.element_data() {
                let name = &element.name.local;
                let is_link = *name == local_name!("a") && element.has_attr(local_name!("href"));
                if is_link || *name == local_name!("button") {
                    return false;
                }
            }
            let select = node
                .primary_styles()
                .map(|style| style.get_ui().user_select);
            match select {
                Some(UserSelect::None) if !decided => return false,
                Some(UserSelect::Auto) | None => {}
                Some(_) => decided = true,
            }
            next = node.flat_parent();
        }
        true
    }
}

/// The word around `offset`, or what else is there between two words. At the
/// edge of a word it is that word, whichever side of the edge was hit.
fn word_at(text: &str, offset: usize) -> (usize, usize) {
    let mut before = None;
    for (start, segment) in text.split_word_bound_indices() {
        let (bounds, is_word) = (
            (start, start + segment.len()),
            segment.contains(char::is_alphanumeric),
        );
        if offset < bounds.1 {
            return before.filter(|_| !is_word).unwrap_or(bounds);
        }
        before = (is_word && offset == bounds.1).then_some(bounds);
    }
    before.unwrap_or((offset, offset))
}

#[cfg(test)]
mod tests {
    use super::word_at;

    #[test]
    fn a_double_click_takes_the_word_it_touches() {
        let text = "one, two";
        let at = |offset| {
            let (start, end) = word_at(text, offset);
            &text[start..end]
        };
        let expected = ["one", "one", "one", "one", " ", "two", "two", "two", "two"];
        for (offset, word) in expected.into_iter().enumerate() {
            assert_eq!(at(offset), word, "at {offset}");
        }
    }
}
