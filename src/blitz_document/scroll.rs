use super::BlitzDocument;

/// Elements that scroll, found by their `id`.
impl BlitzDocument {
    /// How far down the element is scrolled.
    pub(crate) fn element_scroll(&self, id: &str) -> f64 {
        let node = self.inner.get_element_by_id(id);
        node.and_then(|id| self.inner.get_node(id))
            .map_or(0.0, |node| node.scroll_offset().y)
    }

    /// Scrolls the element down by `by`, as far as it goes.
    pub(crate) fn scroll_element_by(&mut self, id: &str, by: f64) {
        if let Some(id) = self.inner.get_element_by_id(id)
            && self.inner.scroll_node_by_has_changed(id, 0.0, -by)
        {
            self.needs_resolve = true;
        }
    }

    /// Scrolls the element as little as it takes to show all of its
    /// descendant `target`.
    pub(crate) fn scroll_element_to_show(&mut self, id: &str, target: &str) {
        let bounds = |id: &str| {
            let id = self.inner.get_element_by_id(id)?;
            self.inner.get_client_bounding_rect(id)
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
