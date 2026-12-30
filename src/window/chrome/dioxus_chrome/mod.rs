//! Browser chrome authored as a Dioxus component and rendered to HTML.
//!
//! This is the single source of truth for the chrome's structure and styling.
//! `chrome_html()` runs the component through `dioxus-ssr` to produce an HTML
//! document, which Blitz lays out and paints: into the window's scene, or into
//! an image for a screenshot.

mod hit_test;
mod render;
#[cfg(test)]
mod tests;

use dioxus::prelude::*;

use super::display::chrome_display_url;
use crate::dom::{NodeKind, NodePtr};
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
    let mut telemetry = DomTelemetry {
        total: 0,
        elements: 0,
        text: 0,
    };
    let mut roots = vec![root.clone()];
    while let Some(root) = roots.pop() {
        for node in root.subtree() {
            telemetry.total += 1;
            match node.kind() {
                NodeKind::Element | NodeKind::Fragment => telemetry.elements += 1,
                NodeKind::Text => telemetry.text += 1,
                _ => {}
            }
            roots.extend(node.template_contents());
        }
    }
    telemetry
}

/// The first `<title>` that is not empty.
fn page_title(root: &NodePtr) -> Option<String> {
    let titles = root.subtree().filter(|node| node.is_tag("title"));
    titles
        .flat_map(|title| title.children())
        .filter_map(|child| child.text())
        .map(|text| text.trim().to_string())
        .find(|text| !text.is_empty())
}

/// Label for a page's tab: its `<title>`, else its URL host. The strip shows
/// as much of it as there is room for.
pub(in crate::window) fn tab_label(url: &str, dom: &NodePtr) -> String {
    const MAX_CHARS: usize = 100;
    let label = page_title(dom).unwrap_or_else(|| url_host(url));
    label.chars().take(MAX_CHARS).collect()
}

/// How many cells of a monospace font `c` takes: letters of Chinese, Japanese
/// and Korean and emoji are twice as wide as others.
fn cells(c: char) -> usize {
    if c >= '\u{2e80}' { 2 } else { 1 }
}

/// The longest start of `chars` that takes at most `max` cells.
fn fitting(chars: impl Iterator<Item = char>, max: usize) -> Vec<char> {
    let mut used = 0;
    chars
        .take_while(|c| {
            used += cells(*c);
            used <= max
        })
        .collect()
}

/// `text`, or its start and an ellipsis if it takes more than `max` cells.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().map(cells).sum::<usize>() <= max {
        return text.to_string();
    }
    // With room for so little, an ellipsis would say less than a letter.
    if max < 3 {
        return fitting(text.chars(), max).into_iter().collect();
    }
    let mut start: String = fitting(text.chars(), max - 1).into_iter().collect();
    start.truncate(start.trim_end().len());
    start + "…"
}

/// What the badge in the address bar says about how the page got here.
fn connection_label(url: &str) -> Option<&'static str> {
    match url.split_once(':')?.0 {
        "https" => Some("TLS"),
        "http" => Some("HTTP"),
        "file" => Some("FILE"),
        _ => None,
    }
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
    pub connection: Option<&'static str>,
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
            connection: connection_label(url),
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

/// Editing view of the address-bar buffer in `max` cells: its end plus a caret,
/// so that the place where typing happens stays visible in the bar.
fn edit_display(buffer: &str, max: usize) -> String {
    if buffer.chars().map(cells).sum::<usize>() < max {
        return format!("{buffer}|");
    }
    let tail = fitting(buffer.chars().rev(), max.saturating_sub(2));
    let tail: String = tail.into_iter().rev().collect();
    format!("…{tail}|")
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
