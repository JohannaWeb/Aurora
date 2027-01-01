use super::BlitzDocument;

/// Elements and how they scroll, found by their `id`.
impl BlitzDocument {
    pub(crate) fn element_rect(&self, id: &str) -> Option<vello::kurbo::Rect> {
        let id = self.inner().get_element_by_id(id)?;
        let rect = self.inner().get_client_bounding_rect(id)?;
        let size = (rect.width, rect.height);
        Some(vello::kurbo::Rect::from_origin_size((rect.x, rect.y), size))
    }

    /// How far down the element is scrolled.
    pub(crate) fn element_scroll(&self, id: &str) -> f64 {
        let document = self.inner();
        let node = document.get_element_by_id(id);
        node.and_then(|id| document.get_node(id))
            .map_or(0.0, |node| node.scroll_offset().y)
    }

    /// Scrolls the element down by `by`, as far as it goes.
    pub(crate) fn scroll_element_by(&mut self, id: &str, by: f64) {
        let id = self.inner().get_element_by_id(id);
        let scroll = |id| self.inner_mut().scroll_node_by_has_changed(id, 0.0, -by);
        if id.is_some_and(scroll) {
            self.needs_resolve = true;
        }
    }

    /// Scrolls the element as little as it takes to show all of its
    /// descendant `target`.
    pub(crate) fn scroll_element_to_show(&mut self, id: &str, target: &str) {
        let bounds = |id: &str| {
            let id = self.inner().get_element_by_id(id)?;
            self.inner().get_client_bounding_rect(id)
        };
        let (Some(element), Some(target)) = (bounds(id), bounds(target)) else {
            return;
        };
        let above = target.y - element.y;
        let below = (target.y + target.height) - (element.y + element.height);
        if above < 0.0 {
            self.scroll_element_by(id, above);
        } else if below > 0.0 {
            self.scroll_element_by(id, below);
        }
    }
}
