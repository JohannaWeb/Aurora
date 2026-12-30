use vello::Scene;

use super::layer::Layer;
use super::view::{address_panel_html, sidebar_html};
use super::{ChromeHit, ChromeProps};
use crate::blitz_document::BlitzDocument;
use crate::identity::Identity;
use crate::window::insets::Insets;

/// Paints the browser's interface and knows what the pointer is on in it.
#[derive(Default)]
pub(in crate::window) struct ChromeRenderer {
    sidebar: Layer,
    address_panel: Layer,
    active_tab: usize,
    /// How far the list of tabs is scrolled.
    tabs_scroll: f64,
}

impl ChromeRenderer {
    /// Lays out the interface of a window of that `size`.
    pub(in crate::window) fn show(
        &mut self,
        props: ChromeProps,
        insets: Insets,
        size: (u32, u32),
        identity: &Identity,
    ) {
        if props.url_edit.is_some() {
            let html = address_panel_html(props.clone(), insets);
            self.address_panel.show(html, size, identity);
        } else {
            self.address_panel.hide();
        }
        let active_tab = props.active_tab;
        let is_new = (self.sidebar).show(sidebar_html(props, insets), size, identity);
        if is_new && let Some(doc) = self.sidebar.doc() {
            doc.scroll_element_by("tabs", self.tabs_scroll);
            if active_tab != self.active_tab {
                doc.scroll_element_to_show("tabs", "active-tab");
            }
            self.tabs_scroll = doc.element_scroll("tabs");
            self.active_tab = active_tab;
        }
    }

    /// What belongs behind the page.
    pub(in crate::window) fn paint_behind_page(&mut self, scene: &mut Scene) {
        self.sidebar.paint(scene);
    }

    /// What belongs in front of the page.
    pub(in crate::window) fn paint_over_page(&mut self, scene: &mut Scene) {
        self.address_panel.paint(scene);
    }

    /// The document behind the page, to paint it into an image.
    pub(in crate::window) fn document_behind_page(&mut self) -> Option<&mut BlitzDocument> {
        self.sidebar.doc()
    }

    pub(in crate::window) fn hit_test(&mut self, x: f32, y: f32) -> Option<ChromeHit> {
        [&mut self.address_panel, &mut self.sidebar]
            .into_iter()
            .find_map(|layer| layer.doc()?.attribute_at(x, y, "data-hit"))
            .and_then(|name| ChromeHit::parse(&name))
    }

    /// Moves the pointer, or takes it away. Returns whether that changes how
    /// the interface looks.
    pub(in crate::window) fn point_at(&mut self, pointer: Option<(f32, f32)>) -> bool {
        self.sidebar.point_at(pointer)
    }

    /// Scrolls the list of tabs. Returns whether it moved.
    pub(in crate::window) fn scroll_tabs(&mut self, by: f64) -> bool {
        let Some(doc) = self.sidebar.doc() else {
            return false;
        };
        doc.scroll_element_by("tabs", by);
        let scroll = doc.element_scroll("tabs");
        let moved = scroll != self.tabs_scroll;
        self.tabs_scroll = scroll;
        moved
    }
}
