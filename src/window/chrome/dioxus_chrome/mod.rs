//! The browser's own interface: a sidebar, and a panel to type addresses in.
//!
//! Dioxus components produce HTML, which Blitz lays out and paints like a
//! page: into the window's scene, or into an image for a screenshot. What the
//! pointer is on comes from that layout too.

mod address;
mod hit_test;
mod icons;
mod layer;
mod render;
#[cfg(test)]
mod tests;
mod view;

use dioxus::prelude::*;

use self::address::Address;
use crate::dom::{NodeKind, NodePtr};
use crate::identity::Identity;
use crate::text_edit::TextEdit;

pub(in crate::window) use hit_test::ChromeHit;
pub(in crate::window) use render::ChromeRenderer;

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

/// Whether a tab can become an essential, with a tile above the tabs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::window) enum Pinning {
    #[default]
    Impossible,
    Possible,
    /// It is one, so it isn't among the other tabs.
    Pinned,
}

/// How the sidebar shows a tab.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TabLabel {
    title: String,
    /// Stands in for the page's icon, on one of six colors.
    letter: String,
    hue: usize,
    /// The page's icon, as a `data:` URL.
    icon: Option<String>,
    pinning: Pinning,
}

impl TabLabel {
    /// For the page at `url`: its `<title>`, else its host.
    pub(in crate::window) fn new(url: &str, dom: &NodePtr) -> Self {
        Self {
            title: page_title(dom).unwrap_or_else(|| url_host(url)),
            ..Self::for_site(url)
        }
    }

    /// Without a title, as a tile.
    pub(in crate::window) fn for_site(url: &str) -> Self {
        let site = Address::new(url).host;
        let letter = site.chars().find(|c| c.is_alphanumeric()).unwrap_or('A');
        Self {
            letter: letter.to_uppercase().collect(),
            hue: site.bytes().map(usize::from).sum::<usize>() % 6,
            ..Self::default()
        }
    }

    pub(in crate::window) fn with_pinning(self, pinning: Pinning) -> Self {
        Self { pinning, ..self }
    }

    pub(in crate::window) fn with_icon(self, icon: Option<&str>) -> Self {
        Self {
            icon: icon.map(str::to_string),
            ..self
        }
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

/// What the interface shows.
#[derive(Props, Clone, PartialEq)]
pub struct ChromeProps {
    address: Address,
    /// The page is the one that Aurora shows in a new tab.
    pub new_tab: bool,
    /// The window has the keyboard.
    pub focused: bool,
    /// The desktop's wallpaper is painted behind the interface.
    pub glass: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    version: &'static str,
    tabs: Vec<TabLabel>,
    active_tab: usize,
    /// The tiles above the tabs.
    pub essentials: Vec<TabLabel>,
    pub active_essential: Option<usize>,
    diagnostics: String,
    identity_initials: String,
    /// What is in the panel, while an address is being typed.
    pub url_edit: Option<TextEdit>,
}

impl ChromeProps {
    pub fn new(
        url: &str,
        diagnostics: String,
        identity: &Identity,
        tabs: Vec<TabLabel>,
        active_tab: usize,
    ) -> Self {
        ChromeProps {
            address: Address::new(url),
            new_tab: false,
            focused: true,
            glass: false,
            can_go_back: false,
            can_go_forward: false,
            version: env!("CARGO_PKG_VERSION"),
            tabs,
            active_tab,
            essentials: Vec::new(),
            active_essential: None,
            diagnostics,
            identity_initials: identity_initials(&identity.name),
            url_edit: None,
        }
    }

    /// Counts the nodes of a page. That walks all of them, so callers keep the
    /// result while nothing changes.
    pub fn diagnostics_for_dom(dom: &NodePtr) -> String {
        let t = dom_telemetry(dom);
        format!("{} nodes · {} text", t.total, t.text)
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
