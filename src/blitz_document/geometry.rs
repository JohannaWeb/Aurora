use blitz_dom::NodeId;
use blitz_traits::shell::{ColorScheme, Viewport};

use crate::dom::NodePtr;

use super::paint::catch_stylo_panic;
use super::{BlitzDocument, BoxSizes, LayoutMetrics, MAX_CONSECUTIVE_PANICS};

impl BlitzDocument {
    pub fn set_viewport(&mut self, width: u32, height: u32) -> bool {
        // See resolve_inner: once unhealthy, skip the Stylo call so a resize
        // storm cannot re-trigger the upstream invalidation panic every frame.
        if !self.healthy {
            return false;
        }
        if self.viewport_size == (width, height) {
            return true;
        }
        let updated = catch_stylo_panic("updating Blitz viewport", || {
            self.inner_mut()
                .set_viewport(Viewport::new(width, height, 1.0, ColorScheme::Light));
        })
        .is_some();
        if updated {
            self.viewport_size = (width, height);
            self.consecutive_panics = 0;
            self.needs_resolve = true;
        } else {
            self.consecutive_panics += 1;
            if self.consecutive_panics >= MAX_CONSECUTIVE_PANICS {
                self.healthy = false;
            }
        }
        updated
    }

    /// The vertical scroll offset currently applied to the Blitz viewport.
    pub fn viewport_scroll_y(&self) -> f64 {
        self.inner().viewport_scroll().y
    }

    pub fn layout_generation(&self) -> u64 {
        self.layout_generation
    }

    /// The viewport layout runs against, in CSS pixels.
    pub fn viewport_css_size(&self) -> (f32, f32) {
        self.inner().viewport().logical_size()
    }

    pub fn document_height(&self) -> f32 {
        let document = self.inner();
        let root = document.root_element();
        document_bottom(root).max(root.final_layout().size.height)
    }

    /// Border-box geometry of `node` from the Blitz/Stylo layout that produced
    /// the current pixels. Position is document-relative (sum of taffy locations
    /// up the box tree), pre-scroll. Returns `None` if the node isn't mapped into
    /// the render tree. This is the authoritative source for JS layout accessors
    /// (`offsetWidth`, `getBoundingClientRect`, …) in normal Blitz mode.
    /// All zero for what isn't shown, which still has the box it had last.
    pub fn dom_node_layout_metrics(&self, node: &NodePtr) -> Option<LayoutMetrics> {
        let node_id = self.blitz_node_id_for_dom(node)?;
        if !self.is_rendered_blitz_id(node_id) {
            return Some(LayoutMetrics::default());
        }
        let document = self.inner();
        let size = document.get_node(node_id)?.final_layout().size;
        let (mut x, mut y) = (0.0_f32, 0.0_f32);
        let mut current = Some(node_id);
        while let Some(id) = current {
            let Some(n) = document.get_node(id) else {
                break;
            };
            x += n.final_layout().location.x;
            y += n.final_layout().location.y;
            // A box's location is relative to its containing block: the
            // out-of-flow containing block for boxes Taffy hoists (absolute,
            // fixed), otherwise its layout parent. The DOM parent is wrong for
            // both hoisted boxes and children of anonymous blocks.
            current = n.containing_block();
        }
        Some(LayoutMetrics {
            x,
            y,
            width: size.width,
            height: size.height,
        })
    }

    /// Border-box geometry of `node` relative to the viewport, as
    /// `getBoundingClientRect` reports it: the document position minus the
    /// scroll offsets of the boxes it scrolls with. A box positioned against
    /// the viewport (fixed, contained by the root box) ignores the viewport
    /// scroll.
    pub fn dom_node_client_rect(&self, node: &NodePtr) -> Option<LayoutMetrics> {
        let node_id = self.blitz_node_id_for_dom(node)?;
        if !self.is_rendered_blitz_id(node_id) {
            return Some(LayoutMetrics::default());
        }
        let document = self.inner();
        let size = document.get_node(node_id)?.final_layout().size;
        let (mut x, mut y) = (0.0_f32, 0.0_f32);
        let mut fixed_to_viewport = false;
        let mut current = Some(node_id);
        while let Some(id) = current {
            let Some(n) = document.get_node(id) else {
                break;
            };
            x += n.final_layout().location.x;
            y += n.final_layout().location.y;
            if id != node_id {
                x -= n.scroll_offset().x as f32;
                y -= n.scroll_offset().y as f32;
            }
            let fixed = n.primary_styles().is_some_and(|style| {
                style.get_box().position == style::computed_values::position::T::Fixed
            });
            let contained_by_root = n
                .containing_block()
                .is_none_or(|cb| n.with(cb).is_root_element());
            if fixed && contained_by_root {
                fixed_to_viewport = true;
            }
            current = n.containing_block();
        }
        if !fixed_to_viewport {
            let scroll = document.viewport_scroll();
            x -= scroll.x as f32;
            y -= scroll.y as f32;
        }
        Some(LayoutMetrics {
            x,
            y,
            width: size.width,
            height: size.height,
        })
    }

    /// Border-box and content-box sizes of `node`, for ResizeObserver. The
    /// content box excludes padding, border and scrollbars.
    pub fn dom_node_box_sizes(&self, node: &NodePtr) -> Option<BoxSizes> {
        let node_id = self.blitz_node_id_for_dom(node)?;
        let document = self.inner();
        let layout = document.get_node(node_id)?.final_layout();
        let (border, padding) = (layout.border, layout.padding);
        let width = layout.size.width;
        let height = layout.size.height;
        let content_width = width
            - border.left
            - border.right
            - padding.left
            - padding.right
            - layout.scrollbar_size.width;
        let content_height = height
            - border.top
            - border.bottom
            - padding.top
            - padding.bottom
            - layout.scrollbar_size.height;
        Some(BoxSizes {
            border_box: (width, height),
            content_box: (content_width.max(0.0), content_height.max(0.0)),
            padding_offset: (padding.left, padding.top),
        })
    }

    /// Scrolls the viewport to `y` CSS pixels. Painting offsets content by it
    /// and culls against the scrolled viewport; layout metrics and hit tests
    /// stay in document coordinates.
    pub fn set_scroll_y(&mut self, y: f64) {
        self.inner_mut()
            .set_viewport_scroll(blitz_dom::Point { x: 0.0, y });
    }

    /// TEMP: walk the tree printing each element's tag, computed size, position
    /// and display, to find where YouTube's height collapses to ~0.
    pub fn debug_layout_sizes(&self) -> String {
        let mut out = String::new();
        self.dump_node(self.inner().root_element().id, 0, &mut out);
        out
    }

    fn dump_node(&self, node_id: NodeId, depth: usize, out: &mut String) {
        if depth > 18 {
            return;
        }
        let document = self.inner();
        let Some(node) = document.get_node(node_id) else {
            return;
        };
        if let Some(el) = node.data.downcast_element() {
            let s = node.final_layout().size;
            let loc = node.final_layout().location;
            let disp = node
                .primary_styles()
                .map(|st| format!("{:?}", st.get_box().get_display()))
                .unwrap_or_else(|| "?".into());
            // Only print element rows that are interesting (skip deep tiny text wrappers).
            out.push_str(&format!(
                "\n{:indent$}{} {}x{} @({:.0},{:.0}) {}",
                "",
                el.name.local,
                s.width as i32,
                s.height as i32,
                loc.x,
                loc.y,
                disp,
                indent = depth * 2
            ));
            // Stop descending once we are clearly inside a collapsed subtree but
            // still show the first couple of children for context.
            let limit = if depth < 6 { 400 } else { 3 };
            for &cid in node.flat_children().iter().take(limit) {
                self.dump_node(cid, depth + 1, out);
            }
        }
    }

    pub fn debug_summary(&self) -> String {
        let document = self.inner();
        let root = document.root_element();
        let mut counts = NodeCounts::default();
        collect_node_counts(root, &mut counts);

        let mut top_tags = Vec::new();
        for &child_id in root.children.iter().take(8) {
            if let Some(node) = document.get_node(child_id) {
                if let Some(el) = node.data.downcast_element() {
                    top_tags.push(el.name.local.to_string());
                } else if matches!(node.data, blitz_dom::NodeData::Text(_)) {
                    top_tags.push("#text".to_string());
                }
            }
        }

        format!(
            "root={} nodes={} elements={} text={} top=[{}] text_len={}",
            root.data
                .downcast_element()
                .map(|el| el.name.local.to_string())
                .unwrap_or_else(|| "#document".to_string()),
            counts.total,
            counts.elements,
            counts.text,
            top_tags.join(","),
            root.text_content().len()
        )
    }
}

fn document_bottom(node: &blitz_dom::Node) -> f32 {
    let own_bottom = node.final_layout().location.y + node.final_layout().size.height;
    node.flat_children()
        .iter()
        .map(|&child_id| document_bottom(node.with(child_id)))
        .fold(own_bottom, f32::max)
}

#[derive(Default)]
struct NodeCounts {
    total: usize,
    elements: usize,
    text: usize,
}

fn collect_node_counts(node: &blitz_dom::Node, counts: &mut NodeCounts) {
    counts.total += 1;
    match &node.data {
        blitz_dom::NodeData::Element(_) | blitz_dom::NodeData::AnonymousBlock(_) => {
            counts.elements += 1;
            for &child_id in node.children.iter() {
                collect_node_counts(node.with(child_id), counts);
            }
        }
        blitz_dom::NodeData::Text(_) => {
            counts.text += 1;
        }
        blitz_dom::NodeData::Document(..)
        | blitz_dom::NodeData::ShadowRoot(..)
        | blitz_dom::NodeData::Comment { .. }
        | blitz_dom::NodeData::Doctype(_)
        | blitz_dom::NodeData::Fragment => {
            for &child_id in node.children.iter() {
                collect_node_counts(node.with(child_id), counts);
            }
        }
    }
}
