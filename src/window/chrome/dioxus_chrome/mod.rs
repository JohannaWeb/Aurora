//! Browser chrome authored as a Dioxus component and rendered to HTML.
//!
//! This is the single source of truth for the chrome's structure and styling.
//! `chrome_html()` runs the component through `dioxus-ssr` to produce an HTML
//! document; both render paths consume that same HTML:
//!   - the live window parses it with Blitz and paints to a Vello scene,
//!   - the screenshot path parses it with Aurora's own layout engine and
//!     rasterizes it to an image.
//!
//! The layout is expressed with absolute positioning (no flexbox) so the two
//! independent layout engines agree on element placement.

mod hit_test;
mod render;
#[cfg(test)]
mod tests;

use dioxus::prelude::*;

use self::hit_test::TAB_LABEL_MAX_CHARS;
use super::display::chrome_display_url;
use crate::dom::{Node, NodePtr};
use crate::identity::Identity;

pub(in crate::window) use hit_test::{ChromeHit, chrome_hit_test};
pub use render::{CHROME_HEIGHT, ChromeRenderer, chrome_html};

/// Live node counts harvested from the real DOM.
/// This is what the chrome's "telemetry" fields report — nothing is faked.
struct DomTelemetry {
    total: usize,
    elements: usize,
    text: usize,
}

/// Walk the real DOM (light children + parsed `<template>` contents) and tally
/// node counts.
fn dom_telemetry(root: &NodePtr) -> DomTelemetry {
    fn walk(node: &NodePtr, t: &mut DomTelemetry) {
        let b = node.borrow();
        match &*b {
            Node::Document { children, .. } => {
                t.total += 1;
                for c in children {
                    walk(c, t);
                }
            }
            Node::Element(el) => {
                t.total += 1;
                t.elements += 1;
                for c in &el.children {
                    walk(c, t);
                }
                if let Some(tc) = &el.template_contents {
                    walk(tc, t);
                }
            }
            Node::Comment(_) | Node::Attr(_) => {
                t.total += 1;
            }
            Node::Text(_) => {
                t.total += 1;
                t.text += 1;
            }
        }
    }
    let mut t = DomTelemetry {
        total: 0,
        elements: 0,
        text: 0,
    };
    walk(root, &mut t);
    t
}

/// First non-empty `<title>` text, searched depth-first with early exit so
/// labelling background tabs doesn't walk their entire (possibly huge) DOMs.
fn page_title(root: &NodePtr) -> Option<String> {
    fn walk(node: &NodePtr, in_title: bool) -> Option<String> {
        let b = node.borrow();
        match &*b {
            Node::Document { children, .. } => children.iter().find_map(|c| walk(c, false)),
            Node::Element(el) => {
                let is_title = el.tag_name.eq_ignore_ascii_case("title");
                el.children
                    .iter()
                    .find_map(|c| walk(c, is_title))
                    .or_else(|| el.template_contents.as_ref().and_then(|tc| walk(tc, false)))
            }
            Node::Text(txt) if in_title => {
                let s = txt.content.trim();
                (!s.is_empty()).then(|| s.to_string())
            }
            _ => None,
        }
    }
    walk(root, false)
}

/// Tab-strip label for a page: its `<title>`, else its URL host.
pub(in crate::window) fn tab_label(url: &str, dom: &NodePtr) -> String {
    page_title(dom)
        .map(|s| truncate(&s, TAB_LABEL_MAX_CHARS))
        .unwrap_or_else(|| truncate(&url_host(url), TAB_LABEL_MAX_CHARS))
}

fn truncate(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        out.push('…');
    }
    out
}

/// Host portion of a URL, for a tab label when the page has no `<title>`.
fn url_host(url: &str) -> String {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url)
        .to_string()
}

/// Data model for the chrome. Pulled out of the old hand-coded painters so the
/// chrome's content is now data-driven rather than baked into draw calls.
#[derive(Props, Clone, PartialEq)]
pub struct ChromeProps {
    pub url: String,
    pub version: String,
    pub tabs: Vec<String>,
    pub active_tab: usize,
    pub diagnostics: String,
    pub identity_initials: String,
    /// `Some(buffer)` while the address bar has keyboard focus; the buffer is
    /// what the user has typed so far and is rendered in place of `url`.
    pub url_edit: Option<String>,
}

impl ChromeProps {
    /// Build single-tab props from the real render state (the screenshot path,
    /// which has no tab strip state). Node counts come from walking the live
    /// DOM and the identity chip from the active `Identity`.
    pub fn from_render_state(url: &str, dom: &NodePtr, identity: &Identity) -> Self {
        Self::from_tabs(url, dom, identity, vec![tab_label(url, dom)], 0)
    }

    /// Format the live DOM telemetry diagnostics string (expensive on large DOMs;
    /// callers in the render loop should cache this across unchanged frames).
    pub fn diagnostics_for_dom(dom: &NodePtr) -> String {
        let t = dom_telemetry(dom);
        format!("{} nodes · {} text", t.total, t.text)
    }

    /// Build props for a live window using pre-computed diagnostics and tab labels
    /// so steady-state video frames do not walk the full DOM on every repaint.
    pub fn from_cached_tabs(
        url: &str,
        diagnostics: String,
        identity: &Identity,
        tabs: Vec<String>,
        active_tab: usize,
    ) -> Self {
        ChromeProps {
            url: chrome_display_url(url),
            version: env!("CARGO_PKG_VERSION").to_string(),
            tabs,
            active_tab,
            diagnostics,
            identity_initials: identity_initials(&identity.name),
            url_edit: None,
        }
    }

    /// Build props for a live window with a full tab strip. `dom` is the active
    /// tab's document (telemetry reports the page being shown); `tabs` are the
    /// pre-computed labels for every open tab.
    pub fn from_tabs(
        url: &str,
        dom: &NodePtr,
        identity: &Identity,
        tabs: Vec<String>,
        active_tab: usize,
    ) -> Self {
        Self::from_cached_tabs(
            url,
            Self::diagnostics_for_dom(dom),
            identity,
            tabs,
            active_tab,
        )
    }
}

/// Editing view of the address-bar buffer: a trailing slice plus a caret, so
/// the end of a long URL (where typing happens) stays visible in the bar.
pub(super) fn edit_display(buffer: &str) -> String {
    const MAX: usize = 90;
    let chars: Vec<char> = buffer.chars().collect();
    if chars.len() > MAX {
        let tail: String = chars[chars.len() - MAX..].iter().collect();
        format!("…{tail}|")
    } else {
        format!("{buffer}|")
    }
}

/// Up-to-two-letter initials from a display name (word initials, else prefix).
fn identity_initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let initials: String = if words.len() >= 2 {
        words
            .iter()
            .take(2)
            .filter_map(|w| w.chars().next())
            .collect()
    } else {
        name.chars().take(2).collect()
    };
    initials.to_uppercase()
}
