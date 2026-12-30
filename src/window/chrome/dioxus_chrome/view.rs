use dioxus::prelude::*;

use super::address::Connection;
use super::{ChromeProps, Pinning, TabLabel, icons};
use crate::window::insets::Insets;

const CSS: &str = include_str!("chrome.css");

#[derive(Props, Clone, PartialEq)]
struct IconProps {
    shape: &'static str,
}

#[allow(non_snake_case)]
fn Icon(props: IconProps) -> Element {
    rsx! {
        span { class: "icon", dangerous_inner_html: icons::svg(props.shape) }
    }
}

#[derive(Props, Clone, PartialEq)]
struct ButtonProps {
    hit: &'static str,
    shape: &'static str,
    enabled: bool,
}

#[allow(non_snake_case)]
fn Button(props: ButtonProps) -> Element {
    rsx! {
        div {
            class: if props.enabled { "button" } else { "button off" },
            "data-hit": props.enabled.then_some(props.hit),
            Icon { shape: props.shape }
        }
    }
}

#[derive(Props, Clone, PartialEq)]
struct SiteIconProps {
    site: TabLabel,
}

/// The icon of a site, or its letter.
#[allow(non_snake_case)]
fn SiteIcon(props: SiteIconProps) -> Element {
    let TabLabel {
        icon, hue, letter, ..
    } = props.site;
    rsx! {
        if let Some(icon) = icon {
            img { class: "site-icon", src: icon }
        } else {
            span { class: "letter hue-{hue}", {letter} }
        }
    }
}

/// The buttons of the window: name, `data-hit` and icon.
const LIGHTS: [(&str, &str, &str); 3] = [
    ("close-light", "close-window", icons::CLOSE),
    ("minimize-light", "minimize-window", icons::MINUS),
    ("maximize-light", "maximize-window", icons::PLUS),
];

// `rsx!` expands interpolated text and attributes such as "{title}" into
// `format!` calls, which clippy flags as useless. That is the idiomatic
// Dioxus spelling, so silence the lint here rather than rewrite the markup.
#[allow(non_snake_case, clippy::useless_format)]
fn Sidebar(props: ChromeProps) -> Element {
    let address = &props.address;
    let connection = match address.connection {
        Connection::Encrypted => icons::LOCK,
        Connection::Open => icons::OPEN_LOCK,
        Connection::File => icons::FILE,
        Connection::Internal => icons::SEARCH,
    };
    let is_empty = address.host.is_empty();
    let tabs = props.tabs.iter().enumerate();
    let tabs = tabs.filter(|(_, tab)| tab.pinning != Pinning::Pinned);
    rsx! {
        div { class: if props.new_tab { "card empty" } else { "card" } }
        div { class: "sidebar",
            div { class: "buttons",
                div { class: if props.focused { "lights" } else { "lights out" },
                    for (name, hit, shape) in LIGHTS {
                        div { class: "light", "data-hit": hit,
                            div { class: "bulb {name}", Icon { shape } }
                        }
                    }
                }
                Button { hit: "back", shape: icons::BACK, enabled: props.can_go_back }
                Button { hit: "forward", shape: icons::FORWARD, enabled: props.can_go_forward }
                Button { hit: "reload", shape: icons::RELOAD, enabled: !props.new_tab }
            }
            div { class: "address", "data-hit": "address",
                Icon { shape: connection }
                div { class: "fade",
                    if is_empty {
                        span { class: "dim", "Enter an address" }
                    } else {
                        span { "{address.host}" }
                        span { class: "dim", "{address.rest}" }
                    }
                }
            }
            if !props.essentials.is_empty() {
                div { class: "essentials",
                    for (i, site) in props.essentials.iter().enumerate() {
                        div {
                            class: if props.active_essential == Some(i) { "tile on" } else { "tile" },
                            "data-hit": "essential {i}",
                            SiteIcon { site: site.clone() }
                            div { class: "unpin", "data-hit": "unpin {i}", Icon { shape: icons::CLOSE } }
                        }
                    }
                }
            }
            div { class: "tabs", id: "tabs",
                for (i, tab) in tabs {
                    div {
                        class: if i == props.active_tab { "tab on" } else { "tab" },
                        id: if i == props.active_tab { "active-tab" },
                        "data-hit": "tab {i}",
                        SiteIcon { site: tab.clone() }
                        div { class: "fade", "{tab.title}" }
                        if tab.pinning == Pinning::Possible {
                            div { class: "pin", "data-hit": "pin {i}", Icon { shape: icons::PIN } }
                        }
                        div { class: "close", "data-hit": "close {i}", Icon { shape: icons::CLOSE } }
                    }
                }
                div { class: "tab new", "data-hit": "new-tab",
                    Icon { shape: icons::PLUS }
                    div { class: "fade", "New Tab" }
                }
            }
            div { class: "foot",
                span { class: "identity", "{props.identity_initials}" }
                span { class: "counters", "{props.diagnostics}" }
                span { class: "version", "{props.version}" }
            }
        }
    }
}

/// The `id` of the field that an address is typed in.
pub(super) const TYPED: &str = "typed";

/// Where an address is typed, over the page.
#[allow(non_snake_case, clippy::useless_format)]
fn AddressPanel(props: ChromeProps) -> Element {
    let here = &props.address.full;
    let typed = props.url_edit.unwrap_or_default();
    // What is typed isn't part of the markup: `ChromeRenderer` puts it in.
    let is_elsewhere = !props.address.host.is_empty() && typed.text() != here;
    rsx! {
        div { class: "stage",
            div { class: "panel", id: "panel", "data-hit": "address-panel",
                div { class: "typing",
                    Icon { shape: icons::SEARCH }
                    input { id: TYPED, placeholder: "Enter an address" }
                }
                if is_elsewhere {
                    div { class: "here",
                        span { class: "dim", "This page" }
                        div { class: "fade", "{here}" }
                    }
                }
            }
        }
    }
}

fn document(view: fn(ChromeProps) -> Element, props: ChromeProps, css: &str) -> String {
    let class = if props.glass { "glass" } else { "" };
    let mut vdom = VirtualDom::new_with_props(view, props);
    vdom.rebuild_in_place();
    let body = dioxus_ssr::render(&vdom);
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>{CSS}{css}</style></head>\
         <body class=\"{class}\">{body}</body></html>"
    )
}

/// The sidebar, and the card that the page is painted on.
pub(super) fn sidebar_html(props: ChromeProps, insets: Insets) -> String {
    let Insets {
        left,
        top,
        right,
        bottom,
    } = insets;
    let css = format!(
        "body {{ background: var(--behind); }}\n.sidebar {{ width: {left}px; }}\n\
         .card {{ left: {left}px; top: {top}px; right: {right}px; bottom: {bottom}px; }}\n"
    );
    document(Sidebar, props, &css)
}

/// The panel, in the middle of the page.
pub(super) fn address_panel_html(props: ChromeProps, insets: Insets) -> String {
    let css = format!(
        ".stage {{ left: {}px; right: {}px; }}\n",
        insets.left, insets.right
    );
    document(AddressPanel, props, &css)
}
