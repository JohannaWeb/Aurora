use blitz_dom::NodeId;
use markup5ever::local_name;

use crate::dom::{NodePtr, ShadowTreeBackend};

use super::BlitzDocument;
use super::build::is_element_node;

impl BlitzDocument {
    /// Walk up from the hit node looking for an `<a href="...">` ancestor.
    /// Coordinates are in document space (scroll already applied by the caller).
    pub fn hit_test_anchor(&self, x: f32, y: f32) -> Option<String> {
        let hit = self.inner.hit(x, y)?;
        let mut node_id = hit.node_id;
        loop {
            let node = self.inner.get_node(node_id)?;
            if node.data.is_element_with_tag_name(&local_name!("a"))
                && let Some(href) = node.data.attr(local_name!("href"))
            {
                return Some(href.to_string());
            }
            node_id = node.parent?;
        }
    }

    pub fn collect_by_tag_dom(&self, tag: &str, start: &NodePtr) -> Option<Vec<NodePtr>> {
        let start_id = self.blitz_node_id_for_dom(start)?;
        let mut out = Vec::new();
        self.collect_by_tag_from_blitz(start_id, tag, start, &mut out);
        Some(out)
    }

    pub fn hit_test_dom_node(&self, x: f32, y: f32) -> Option<NodePtr> {
        let mut node_id = self.inner.hit(x, y)?.node_id;
        loop {
            if let Some(node) = self.blitz_to_legacy.get(&node_id) {
                return Some(node.clone());
            }
            node_id = self.inner.get_node(node_id)?.parent?;
        }
    }

    /// `document.elementFromPoint`: hit-tests a point given relative to the
    /// viewport. Points outside the viewport hit nothing.
    /// <https://drafts.csswg.org/cssom-view/#dom-document-elementfrompoint>
    pub fn hit_test_viewport_point(&self, x: f32, y: f32) -> Option<NodePtr> {
        let (width, height) = self.viewport_css_size();
        if !(0.0..=width).contains(&x) || !(0.0..=height).contains(&y) {
            return None;
        }
        let scroll = self.inner.viewport_scroll();
        self.hit_test_dom_node(x + scroll.x as f32, y + scroll.y as f32)
    }

    /// Whether `node` is in the render tree and neither it nor an ancestor is
    /// `display: none`.
    pub fn is_rendered(&self, node: &NodePtr) -> bool {
        let Some(id) = self.blitz_node_id_for_dom(node) else {
            return false;
        };
        self.is_rendered_blitz_id(id)
    }

    fn is_rendered_blitz_id(&self, mut current: NodeId) -> bool {
        loop {
            let Some(blitz_node) = self.inner.get_node(current) else {
                return false;
            };
            if blitz_node.is_element()
                && blitz_node
                    .primary_styles()
                    .is_none_or(|style| style.clone_display().is_none())
            {
                return false;
            }
            let Some(parent) = blitz_node.parent else {
                return true;
            };
            current = parent;
        }
    }

    /// Parses `query` as a CSS media query list and evaluates it against the
    /// document's Stylo device, returning `(matches, serialized_media)`.
    pub fn matches_media_query(&mut self, query: &str) -> (bool, String) {
        if query.trim().is_empty() {
            return (true, String::new());
        }
        if has_disallowed_media_tokens(query) {
            return (false, "not all".to_string());
        }
        use style::shared_lock::ToCssWithGuard as _;
        use style::stylesheets::StylesheetInDocument as _;
        let css = format!("@media {query} {{\n}}");
        let sheet = self
            .inner
            .make_stylesheet(css, style::stylesheets::Origin::Author);
        let lock = self.inner.guard().clone();
        let guard = lock.read();
        let rules = sheet.contents(&guard).rules.read_with(&guard);
        let [style::stylesheets::CssRule::Media(rule)] = rules.0.as_slice() else {
            return (false, "not all".to_string());
        };
        let serialized = rule.to_css_string(&guard);
        let media = serialized
            .strip_prefix("@media ")
            .and_then(|s| s.strip_suffix(" {\n}"))
            .unwrap_or(query)
            .to_string();
        let media_list = rule.media_queries.read_with(&guard);
        let device = self.inner.stylist_device();
        let matches = media_list.evaluate(
            device,
            style::context::QuirksMode::NoQuirks,
            &mut style::stylesheets::CustomMediaEvaluator::none(),
        );
        (matches, media)
    }

    fn collect_by_tag_from_blitz(
        &self,
        node_id: NodeId,
        tag: &str,
        start: &NodePtr,
        out: &mut Vec<NodePtr>,
    ) {
        let Some(node) = self.inner.get_node(node_id) else {
            return;
        };
        if let Some(element) = node.data.downcast_element()
            && (tag == "*" || (*element.name.local).eq_ignore_ascii_case(tag))
            && let Some(dom_node) = self.dom_node_for_blitz_id(node_id)
            && is_element_node(&dom_node)
            && query_can_see(start, &dom_node)
        {
            out.push(dom_node);
        }
        for child_id in node.children.iter().copied() {
            self.collect_by_tag_from_blitz(child_id, tag, start, out);
        }
    }

    /// Updates Blitz hover (`:hover`) state at document coordinates `(x, y)`.
    /// Returns whether hover state or overlay scrollbars changed.
    pub fn set_hover_to(&mut self, x: f32, y: f32) -> bool {
        let changed = self.inner.set_hover_to(x, y);
        if changed {
            self.needs_resolve = true;
        }
        changed
    }

    /// Clears Blitz hover state when the pointer leaves the page viewport.
    pub fn clear_hover(&mut self) -> bool {
        let changed = self.inner.clear_hover();
        if changed {
            self.needs_resolve = true;
        }
        changed
    }

    /// Marks the currently hovered node as `:active` on pointer press.
    pub fn activate_hover_node(&mut self) -> bool {
        let changed = self.inner.active_node();
        if changed {
            self.needs_resolve = true;
        }
        changed
    }

    /// Clears the `:active` state on pointer release.
    pub fn unactivate_hover_node(&mut self) -> bool {
        let changed = self.inner.unactive_node();
        if changed {
            self.needs_resolve = true;
        }
        changed
    }

    /// Returns the cursor icon for the currently hovered layout node, if known.
    pub fn cursor_icon(&self) -> Option<winit::window::CursorIcon> {
        self.inner.get_cursor()
    }

    /// Syncs DOM focus (`:focus` / `:focus-visible`) to Blitz for `node`, or clears it.
    pub fn set_focus_node(&mut self, node: Option<&NodePtr>) -> bool {
        let changed = match node {
            Some(node) => self
                .blitz_node_id_for_dom(node)
                .is_some_and(|id| self.inner.set_focus_to(id)),
            None => {
                let had_focus = self.inner.get_focussed_node_id().is_some();
                self.inner.clear_focus();
                had_focus
            }
        };
        if changed {
            self.needs_resolve = true;
        }
        changed
    }
}

fn nearest_shadow_root(node: &NodePtr) -> Option<NodePtr> {
    crate::dom::SyntheticShadowTreeBackend.nearest_shadow_root(node)
}

fn query_can_see(start: &NodePtr, found: &NodePtr) -> bool {
    match (nearest_shadow_root(start), nearest_shadow_root(found)) {
        (Some(start_root), Some(found_root)) => std::rc::Rc::ptr_eq(&start_root, &found_root),
        (None, None) => true,
        _ => false,
    }
}

/// Rejects syntax that could escape an `@media <query> {}` wrapper before
/// handing the query to Stylo's media list parser.
fn has_disallowed_media_tokens(query: &str) -> bool {
    fn scan(parser: &mut cssparser::Parser<'_, '_>) -> bool {
        while let Ok(token) = parser.next() {
            match token {
                cssparser::Token::CurlyBracketBlock
                | cssparser::Token::CloseCurlyBracket
                | cssparser::Token::Semicolon
                | cssparser::Token::BadString(_)
                | cssparser::Token::BadUrl(_) => return true,
                cssparser::Token::ParenthesisBlock
                | cssparser::Token::SquareBracketBlock
                | cssparser::Token::Function(_) => {
                    let invalid = parser.parse_nested_block(|nested| {
                        Ok::<_, cssparser::ParseError<'_, ()>>(scan(nested))
                    });
                    if invalid.unwrap_or(true) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }
    let mut input = cssparser::ParserInput::new(query);
    let mut parser = cssparser::Parser::new(&mut input);
    scan(&mut parser)
}
