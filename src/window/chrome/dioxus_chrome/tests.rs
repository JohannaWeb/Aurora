use super::hit_test::{
    TAB_GAP, TAB_HEIGHT, TAB_MAX_WIDTH, TAB_STRIP_LEFT, TAB_TOP, TabStrip, URLBAR_HEIGHT,
    URLBAR_LEFT, URLBAR_RIGHT_INSET, URLBAR_TOP,
};
use super::*;
use crate::identity::{Capabilities, Identity, IdentityKind};

const WIN_W: f64 = 1000.0;

#[test]
fn hit_test_resolves_tabs_close_buttons_and_new_tab() {
    let tab0_left = TAB_STRIP_LEFT;
    let tab1_left = TAB_STRIP_LEFT + TAB_MAX_WIDTH + TAB_GAP;
    let y = TAB_TOP + TAB_HEIGHT / 2.0;

    assert_eq!(
        chrome_hit_test(tab0_left + 10.0, y, 2, WIN_W),
        Some(ChromeHit::ActivateTab(0))
    );
    assert_eq!(
        chrome_hit_test(tab1_left + 10.0, y, 2, WIN_W),
        Some(ChromeHit::ActivateTab(1))
    );
    assert_eq!(
        chrome_hit_test(tab0_left + TAB_MAX_WIDTH - 5.0, y, 2, WIN_W),
        Some(ChromeHit::CloseTab(0))
    );
    assert_eq!(
        chrome_hit_test(tab1_left + TAB_MAX_WIDTH + TAB_GAP + 8.0, y, 2, WIN_W),
        Some(ChromeHit::NewTab)
    );
    // In the gap between tabs: nothing.
    assert_eq!(
        chrome_hit_test(tab0_left + TAB_MAX_WIDTH + 2.0, y, 2, WIN_W),
        None
    );
    // Outside the tab band vertically: nothing.
    assert_eq!(
        chrome_hit_test(tab0_left + 10.0, TAB_TOP + TAB_HEIGHT + 5.0, 2, WIN_W),
        None
    );
    // Left of the strip (brand area): nothing.
    assert_eq!(chrome_hit_test(50.0, y, 2, WIN_W), None);
}

#[test]
fn hit_test_resolves_url_bar() {
    let y = URLBAR_TOP + URLBAR_HEIGHT / 2.0;

    assert_eq!(
        chrome_hit_test(URLBAR_LEFT + 40.0, y, 1, WIN_W),
        Some(ChromeHit::UrlBar)
    );
    assert_eq!(chrome_hit_test(20.0, y, 1, WIN_W), Some(ChromeHit::Back));
    assert_eq!(chrome_hit_test(44.0, y, 1, WIN_W), Some(ChromeHit::Forward));
    assert_eq!(chrome_hit_test(68.0, y, 1, WIN_W), Some(ChromeHit::Reload));
    // Left of the bar (nav gap): nothing.
    assert_eq!(chrome_hit_test(URLBAR_LEFT - 10.0, y, 1, WIN_W), None);
    // Right of the bar, inside the diagnostics inset: nothing.
    assert_eq!(
        chrome_hit_test(WIN_W - URLBAR_RIGHT_INSET + 10.0, y, 1, WIN_W),
        None
    );
    // Row 1 above the bar is not the bar.
    assert_ne!(
        chrome_hit_test(URLBAR_LEFT + 40.0, TAB_TOP + 2.0, 1, WIN_W),
        Some(ChromeHit::UrlBar)
    );
}

#[test]
fn edit_display_appends_caret_and_keeps_the_tail_visible() {
    assert_eq!(edit_display("example.com", 12), "example.com|");
    assert_eq!(edit_display("example.com", 11), "…ample.com|");
    assert_eq!(edit_display("", 0), "…|");
}

#[test]
fn chrome_html_renders_every_tab_with_positioned_slots() {
    let identity = Identity::new(
        "did:aurora:test",
        "Aurora Test",
        IdentityKind::Agent,
        Capabilities::sandboxed().unrestricted_local_files(true),
    );
    let dom =
        crate::html::Parser::new("<html><head><title>Alpha</title></head><body></body></html>")
            .parse_document();
    let props = ChromeProps::from_tabs(
        "https://example.com/",
        &dom,
        &identity,
        vec!["Alpha".into(), "Beta".into()],
        1,
    );
    let html = chrome_html(props, WIN_W as u32);

    assert!(html.contains("tab tab-off slot-0"));
    assert!(html.contains("tab tab-on slot-1"));
    assert!(html.contains("Alpha"));
    assert!(html.contains("Beta"));
    assert!(html.contains(".slot-1 { left: 356px; width: 200px; }"));
    assert!(html.contains("tab-new"));
    // Idle address bar shows the page URL.
    assert!(html.contains("urlbar urlbar-off"));
    assert!(html.contains("example.com"));
}

#[test]
fn chrome_html_renders_the_edit_buffer_when_the_bar_is_focused() {
    let identity = Identity::new(
        "did:aurora:test",
        "Aurora Test",
        IdentityKind::Agent,
        Capabilities::sandboxed().unrestricted_local_files(true),
    );
    let dom = crate::html::Parser::new("<html><body></body></html>").parse_document();
    let mut props = ChromeProps::from_render_state("https://example.com/", &dom, &identity);
    props.url_edit = Some("wikipedia.o".to_string());

    let html = chrome_html(props, WIN_W as u32);

    assert!(html.contains("urlbar urlbar-on"));
    assert!(html.contains("url url-edit"));
    assert!(html.contains("wikipedia.o|"), "buffer + caret is rendered");
    assert!(
        !html.contains("example.com/"),
        "page URL is replaced while editing"
    );
}

#[test]
fn tab_label_prefers_title_and_falls_back_to_host() {
    let titled = crate::html::Parser::new(
        "<html><head><title>  Page Title  </title></head><body></body></html>",
    )
    .parse_document();
    assert_eq!(tab_label("https://example.com/x", &titled), "Page Title");

    let untitled = crate::html::Parser::new("<html><body>hi</body></html>").parse_document();
    assert_eq!(tab_label("https://example.com/x", &untitled), "example.com");
}

#[test]
fn text_is_cut_to_the_cells_it_has() {
    assert_eq!(truncate("Aurora", 6), "Aurora");
    assert_eq!(truncate("Aurora", 5), "Auro…");
    assert_eq!(truncate("GitHub - Johanna", 8), "GitHub…");
    assert_eq!(truncate("日本語", 5), "日本…");
    assert_eq!(truncate("Aurora", 2), "Au");
    assert_eq!(truncate("Aurora", 0), "");
}

/// Every tab and the button for a new one stay in the window, however many
/// there are.
#[test]
fn tabs_share_the_room_there_is() {
    let y = TAB_TOP + TAB_HEIGHT / 2.0;
    let count = 30;
    let strip = TabStrip::new(count, WIN_W);
    for i in 0..count {
        let last_pixel = strip.tab_left(i) + strip.tab_width() - 1.0;
        assert_eq!(
            chrome_hit_test(last_pixel, y, count, WIN_W),
            Some(ChromeHit::ActivateTab(i))
        );
    }
    let plus = strip.new_tab_left() + 8.0;
    assert!(plus < WIN_W - 60.0);
    assert_eq!(
        chrome_hit_test(plus, y, count, WIN_W),
        Some(ChromeHit::NewTab)
    );
}

#[test]
fn the_badge_says_how_the_page_got_here() {
    assert_eq!(connection_label("https://a.com/"), Some("TLS"));
    assert_eq!(connection_label("http://a.com/"), Some("HTTP"));
    assert_eq!(connection_label("file:///a.html"), Some("FILE"));
    assert_eq!(connection_label("about:blank"), None);
}
