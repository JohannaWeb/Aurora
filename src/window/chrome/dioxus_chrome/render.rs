use vello::Scene;

use super::layer::Layer;
use super::view::{TYPED, address_panel_html, sidebar_html};
use super::{ChromeHit, ChromeProps};
use crate::blitz_document::BlitzDocument;
use crate::identity::Identity;
use crate::window::glass::Glass;
use crate::window::insets::Insets;

/// As in the style sheet.
const PANEL_RADIUS: f64 = 16.0;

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
        if let Some(typed) = props.url_edit.clone() {
            let html = address_panel_html(props.clone(), insets);
            self.address_panel.show(html, size, identity);
            if let Some(doc) = self.address_panel.doc() {
                doc.edit_element(TYPED, &typed);
            }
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
    pub(in crate::window) fn paint_over_page(&mut self, scene: &mut Scene, glass: &Glass) {
        let panel = (self.address_panel.doc()).and_then(|doc| doc.element_rect("panel"));
        if let Some(panel) = panel {
            glass.paint(scene, &panel.to_rounded_rect(PANEL_RADIUS));
        }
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

    /// The button went down on the address that is being typed, for the
    /// `clicks`th time in a row. Returns the ends of the selection.
    pub(in crate::window) fn press_address(
        &mut self,
        point: (f32, f32),
        clicks: u32,
        extend: bool,
    ) -> Option<(usize, usize)> {
        let doc = self.address_panel.doc()?;
        doc.press_element(TYPED, point, clicks, extend)
    }

    /// Selects up to the pointer, wherever that is.
    pub(in crate::window) fn drag_address(&mut self, point: (f32, f32)) -> Option<(usize, usize)> {
        self.address_panel.doc()?.drag_in_element(TYPED, point)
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
