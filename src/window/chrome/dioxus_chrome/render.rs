use dioxus::prelude::*;

use super::hit_test::{
    TAB_CLOSE_WIDTH, TAB_HEIGHT, TAB_TOP, TabStrip, URLBAR_HEIGHT, URLBAR_LEFT, URLBAR_RIGHT_INSET,
    URLBAR_TOP,
};
use super::{ChromeProps, edit_display, truncate};
use crate::identity::Identity;
use crate::window::BROWSER_CHROME_HEIGHT;

// `rsx!` expands interpolated text and attributes such as "{label}" into
// `format!` calls, which clippy flags as useless. That is the idiomatic
// Dioxus spelling, so silence the lint here rather than rewrite the markup.
#[allow(non_snake_case, clippy::useless_format)]
fn Chrome(props: ChromeProps) -> Element {
    // Focused/idle address-bar classes share no properties (like the tab
    // strip) so nothing depends on cascade order.
    let (urlbar_class, url_class, url_text) = match &props.url_edit {
        Some(buffer) => ("urlbar urlbar-on", "url url-edit", buffer),
        None => ("urlbar urlbar-off", "url url-view", &props.url),
    };
    // The badge is about the page, not about what is being typed.
    let connection = props.connection.filter(|_| props.url_edit.is_none());
    rsx! {
        div { class: "chrome",
            // ── row 1: brand + tab strip ............ engine · identity ──
            div { class: "logo-box" }
            span { class: "brand", "AURORA" }
            span { class: "ver", "{props.version}" }
            for (i, label) in props.tabs.iter().enumerate() {
                span {
                    class: if i == props.active_tab { "tab tab-on slot-{i}" } else { "tab tab-off slot-{i}" },
                    "{label}"
                }
                span { class: "tab-close close-slot-{i}", "×" }
            }
            span { class: "tab-new", "+" }
            span { class: "id", "{props.identity_initials}" }

            // ── row 2: nav + url ............ live counters ──
            span { class: "nav nav-back", "‹" }
            span { class: "nav nav-fwd", "›" }
            span { class: "nav nav-reload", "↻" }
            div { class: "{urlbar_class}" }
            if let Some(label) = connection {
                span { class: if label == "TLS" { "conn conn-tls" } else { "conn conn-open" }, "{label}" }
            }
            span { class: "{url_class}", "{url_text}" }
            span { class: "diag", "{props.diagnostics}" }
        }
    }
}

/// CSS for the chrome. Two slim 36px bands. One border weight, one accent
/// (pink), quiet greys for secondary/debug text.
const CHROME_CSS: &str = r#"
* { margin: 0; padding: 0; box-sizing: border-box; }
html, body { background: transparent; font-family: monospace; }
.chrome {
    position: absolute; left: 0; top: 0; right: 0; height: 72px;
    background: rgb(253,244,248);
    border-bottom: 1px solid rgb(240,214,225);
}
.chrome span, .chrome div {
    position: absolute; display: block; white-space: nowrap; overflow: hidden;
}

/* row 1 ─ baseline at y=11, band 0-36 */
.logo-box { left: 14px; top: 12px; width: 12px; height: 12px; background: rgb(255,158,196); }
.brand { left: 34px; top: 11px; font-size: 13px; color: rgb(122,59,81); }
.ver { left: 112px; top: 13px; font-size: 11px; color: rgb(199,155,176); }
/* Tab strip. `geometry_css` generates where the tabs and the URL bar are, from
   the same numbers the click hit-test uses. Active/inactive classes
   deliberately share no properties, so no cascade-order rules are needed. */
.tab { font-size: 12px; padding-top: 4px; }
.tab-on { background: rgb(255,231,240); color: rgb(105,54,76); }
.tab-off { background: rgb(250,238,244); color: rgb(178,138,156); }
.tab-close { top: 11px; font-size: 11px; color: rgb(199,155,176); }
.tab-new { top: 10px; font-size: 14px; color: rgb(150,99,121); }
.id {
    right: 14px; top: 8px; height: 20px;
    background: rgb(255,158,196); color: rgb(255,255,255);
    font-size: 11px; padding: 3px 8px 0 8px;
}

/* row 2 ─ baseline at y=46, band 36-72 */
.nav { top: 43px; font-size: 16px; color: rgb(150,99,121); }
.nav-back { left: 16px; }
.nav-fwd { left: 40px; }
.nav-reload { left: 64px; }
.urlbar-off { background: rgb(255,249,251); border: 1px solid rgb(240,214,225); }
.urlbar-on { background: rgb(255,255,255); border: 1px solid rgb(255,158,196); }
.conn { left: 106px; top: 46px; font-size: 10px; }
.conn-tls { color: rgb(198,87,133); }
.conn-open { color: rgb(138,100,117); }
.url { top: 45px; font-size: 13px; }
.url-view { color: rgb(138,100,117); }
.url-edit { color: rgb(105,54,76); }
.diag { right: 14px; top: 47px; font-size: 11px; color: rgb(184,160,173); }
"#;

/// Width of a character in the chrome's monospace font, in font sizes. Text
/// that is wider after all is clipped.
const CHAR_WIDTH: f64 = 0.61;
const TAB_FONT_SIZE: f64 = 12.0;
const URL_FONT_SIZE: f64 = 13.0;

/// How many characters fit into `width`.
fn chars_in(width: f64, font_size: f64) -> usize {
    (width / (font_size * CHAR_WIDTH)).max(0.0) as usize
}

/// Left edge of the address: the start of the bar, or after its badge.
fn url_left(props: &ChromeProps) -> f64 {
    let has_badge = props.connection.is_some() && props.url_edit.is_none();
    URLBAR_LEFT + if has_badge { 50.0 } else { 10.0 }
}

fn url_width(props: &ChromeProps, window_width: f64) -> f64 {
    (window_width - URLBAR_RIGHT_INSET - 8.0 - url_left(props)).max(0.0)
}

/// Space left and right of a tab's label.
fn tab_padding(strip: &TabStrip) -> (f64, f64) {
    if strip.has_close_buttons() {
        (12.0, TAB_CLOSE_WIDTH + 4.0)
    } else {
        (4.0, 2.0)
    }
}

/// Positions of the tabs and the URL bar, generated as classes (rather than
/// inline styles) so the markup only needs class-based absolute positioning.
fn geometry_css(props: &ChromeProps, window_width: f64) -> String {
    let strip = TabStrip::new(props.tabs.len(), window_width);
    let tab_width = strip.tab_width();
    let (padding_left, padding_right) = tab_padding(&strip);
    let mut css = format!(
        ".urlbar {{ left: {URLBAR_LEFT}px; top: {URLBAR_TOP}px; height: {URLBAR_HEIGHT}px; \
         right: {URLBAR_RIGHT_INSET}px; }}\n\
         .url {{ left: {}px; width: {}px; }}\n\
         .tab {{ top: {TAB_TOP}px; height: {TAB_HEIGHT}px; \
         padding-left: {padding_left}px; padding-right: {padding_right}px; }}\n\
         .tab-new {{ left: {}px; }}\n",
        url_left(props),
        url_width(props, window_width),
        strip.new_tab_left() + 4.0
    );
    for i in 0..props.tabs.len() {
        let left = strip.tab_left(i);
        let close_left = left + tab_width - TAB_CLOSE_WIDTH;
        css.push_str(&format!(
            ".slot-{i} {{ left: {left}px; width: {tab_width}px; }}\n\
             .close-slot-{i} {{ left: {close_left}px; }}\n"
        ));
    }
    if !strip.has_close_buttons() {
        css.push_str(".chrome .tab-close { display: none; }\n");
    }
    css
}

/// Cuts the texts of the chrome to the room that a window has for them.
fn fit_texts(props: &mut ChromeProps, window_width: f64) {
    let strip = TabStrip::new(props.tabs.len(), window_width);
    let (padding_left, padding_right) = tab_padding(&strip);
    let label_width = strip.tab_width() - padding_left - padding_right;
    let label_chars = chars_in(label_width, TAB_FONT_SIZE);
    for label in &mut props.tabs {
        *label = truncate(label, label_chars);
    }
    let url_chars = chars_in(url_width(props, window_width), URL_FONT_SIZE);
    props.url = truncate(&props.url, url_chars);
    props.url_edit = (props.url_edit.as_deref()).map(|buffer| edit_display(buffer, url_chars));
}

/// Render the chrome component for a window that is `width` wide to a complete
/// HTML document string.
pub fn chrome_html(mut props: ChromeProps, width: u32) -> String {
    let width = f64::from(width);
    fit_texts(&mut props, width);
    let geometry_css = geometry_css(&props, width);
    let mut vdom = VirtualDom::new_with_props(Chrome, props);
    vdom.rebuild_in_place();
    let body = dioxus_ssr::render(&vdom);
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>{CHROME_CSS}{geometry_css}</style></head><body>{body}</body></html>"
    )
}

/// The chrome's fixed height in CSS pixels.
pub const CHROME_HEIGHT: u32 = BROWSER_CHROME_HEIGHT as u32;

/// Live-window chrome renderer: parses the Dioxus-authored chrome HTML with
/// Blitz and paints it into the Vello scene. The parsed document is cached and
/// only rebuilt when the HTML or width actually changes (the chrome is static
/// across most frames), so steady-state frames just re-paint.
#[derive(Default)]
pub struct ChromeRenderer {
    cached_html: String,
    width: u32,
    doc: Option<crate::blitz_document::BlitzDocument>,
}

impl ChromeRenderer {
    pub fn paint(
        &mut self,
        scene: &mut vello::Scene,
        width: u32,
        props: ChromeProps,
        identity: &Identity,
    ) {
        let html = chrome_html(props, width);
        if self.doc.is_none() || html != self.cached_html || width != self.width {
            self.doc = crate::blitz_document::BlitzDocument::try_from_html(
                &html,
                None,
                identity,
                width,
                CHROME_HEIGHT,
            );
            self.cached_html = html;
            self.width = width;
        }
        if let Some(doc) = self.doc.as_mut() {
            let _paint_result = doc.paint_to_scene(scene, width, CHROME_HEIGHT);
        }
    }
}
