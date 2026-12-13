use dioxus::prelude::*;

use super::hit_test::{TAB_CLOSE_WIDTH, TAB_GAP, TAB_STRIP_LEFT, TAB_WIDTH};
use super::{ChromeProps, edit_display};
use crate::identity::Identity;
use crate::window::BROWSER_CHROME_HEIGHT;

// `rsx!` expands interpolated text and attributes such as "{label}" into
// `format!` calls, which clippy flags as useless. That is the idiomatic
// Dioxus spelling, so silence the lint here rather than rewrite the markup.
#[allow(non_snake_case, clippy::useless_format)]
fn Chrome(props: ChromeProps) -> Element {
    // Focused/idle address-bar classes share no properties (like the tab
    // strip) so neither render path depends on cascade order.
    let (urlbar_class, url_class, url_text) = match &props.url_edit {
        Some(buffer) => ("urlbar urlbar-on", "url url-edit", edit_display(buffer)),
        None => ("urlbar urlbar-off", "url url-view", props.url.clone()),
    };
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
            span { class: "tls", "TLS" }
            span { class: "{url_class}", "{url_text}" }
            span { class: "diag", "{props.diagnostics}" }
        }
    }
}

/// CSS for the chrome. Two slim 36px bands; absolute positioning keeps Blitz and
/// Aurora's own (Taffy-backed) layout engine in agreement. One border weight,
/// one accent (pink), quiet greys for secondary/debug text.
const CHROME_CSS: &str = r#"
* { margin: 0; padding: 0; box-sizing: border-box; }
html, body { background: transparent; font-family: monospace; }
.chrome {
    position: absolute; left: 0; top: 0; right: 0; height: 72px;
    background: rgb(253,244,248);
    border-bottom: 1px solid rgb(240,214,225);
}
/* display:block keeps every chrome node out of inline flow so the Taffy-backed
   layout path (which supports absolute positioning) is selected over the legacy
   inline engine. */
.chrome span, .chrome div { position: absolute; display: block; }

/* row 1 ─ baseline at y=11, band 0-36 */
.logo-box { left: 14px; top: 12px; width: 12px; height: 12px; background: rgb(255,158,196); }
.brand { left: 34px; top: 11px; font-size: 13px; color: rgb(122,59,81); }
.ver { left: 112px; top: 13px; font-size: 11px; color: rgb(199,155,176); }
/* Tab strip. Positions (left/width) are generated per slot by `tab_slot_css`
   from the same constants the click hit-test uses. Active/inactive classes
   deliberately share no properties, so no cascade-order rules are needed. */
.tab { top: 7px; height: 22px; font-size: 12px; padding: 4px 0 0 12px; }
.tab-on { background: rgb(255,231,240); color: rgb(105,54,76); }
.tab-off { background: rgb(250,238,244); color: rgb(178,138,156); }
.tab-close { top: 11px; font-size: 11px; color: rgb(199,155,176); }
.tab-new { top: 10px; font-size: 14px; color: rgb(150,99,121); }
.id {
    right: 14px; top: 8px; height: 20px;
    background: rgb(255,158,196); color: rgb(255,255,255);
    font-size: 11px; padding: 3px 0 0 8px;
}

/* row 2 ─ baseline at y=46, band 36-72 */
.nav { top: 43px; font-size: 16px; color: rgb(150,99,121); }
.nav-back { left: 16px; }
.nav-fwd { left: 40px; }
.nav-reload { left: 64px; }
.urlbar { left: 96px; top: 42px; right: 180px; height: 24px; }
.urlbar-off { background: rgb(255,249,251); border: 1px solid rgb(240,214,225); }
.urlbar-on { background: rgb(255,255,255); border: 1px solid rgb(255,158,196); }
.tls {
    left: 106px; top: 46px; font-size: 10px; color: rgb(198,87,133);
}
.url { left: 146px; top: 45px; font-size: 13px; }
.url-view { color: rgb(138,100,117); }
.url-edit { color: rgb(105,54,76); }
.diag { right: 16px; top: 47px; width: 170px; font-size: 11px; color: rgb(184,160,173); }
"#;

/// Per-slot tab positions, generated as classes (rather than inline styles)
/// so both render paths only need class-based absolute positioning.
fn tab_slot_css(tab_count: usize) -> String {
    let mut css = String::new();
    for i in 0..tab_count {
        let left = TAB_STRIP_LEFT + i as f64 * (TAB_WIDTH + TAB_GAP);
        let close_left = left + TAB_WIDTH - TAB_CLOSE_WIDTH;
        css.push_str(&format!(
            ".slot-{i} {{ left: {left}px; width: {TAB_WIDTH}px; }}\n\
             .close-slot-{i} {{ left: {close_left}px; }}\n"
        ));
    }
    let plus_left = TAB_STRIP_LEFT + tab_count as f64 * (TAB_WIDTH + TAB_GAP) + 4.0;
    css.push_str(&format!(".tab-new {{ left: {plus_left}px; }}\n"));
    css
}

/// Render the chrome component to a complete HTML document string.
pub fn chrome_html(props: ChromeProps) -> String {
    let slot_css = tab_slot_css(props.tabs.len());
    let mut vdom = VirtualDom::new_with_props(Chrome, props);
    vdom.rebuild_in_place();
    let body = dioxus_ssr::render(&vdom);
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>{CHROME_CSS}{slot_css}</style></head><body>{body}</body></html>"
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
        let html = chrome_html(props);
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
