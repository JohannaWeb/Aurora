use super::address::Connection;
use super::*;
use crate::identity::{Capabilities, IdentityKind};
use crate::window::insets::Insets;

const SIZE: (u32, u32) = (1000, 700);

fn identity() -> Identity {
    Identity::new(
        "did:aurora:test",
        "Aurora Test",
        IdentityKind::Agent,
        Capabilities::sandboxed(),
    )
}

fn label(title: &str) -> TabLabel {
    let dom = crate::html::Parser::new(&format!("<title>{title}</title>")).parse_document();
    TabLabel::new("https://www.example.com/", &dom)
}

fn props(tab_count: usize, active_tab: usize) -> ChromeProps {
    let tabs = (0..tab_count).map(|i| label(&format!("Tab {i}"))).collect();
    let url = "https://www.example.com/a/page?q=1";
    ChromeProps::new(
        url,
        "1 nodes · 1 text".into(),
        &identity(),
        tabs,
        active_tab,
    )
}

fn shown(props: ChromeProps) -> ChromeRenderer {
    let mut chrome = ChromeRenderer::default();
    chrome.show(props, Insets::BROWSER, SIZE, &identity());
    chrome
}

/// Everything that the pointer meets from top to bottom at `x`.
fn hits_down(chrome: &mut ChromeRenderer, x: f32) -> Vec<ChromeHit> {
    let mut hits: Vec<_> = (0..SIZE.1)
        .filter_map(|y| chrome.hit_test(x, y as f32 + 0.5))
        .collect();
    hits.dedup();
    hits
}

#[test]
fn the_pointer_finds_what_the_sidebar_shows() {
    let mut chrome = shown(props(3, 1));
    assert_eq!(
        hits_down(&mut chrome, 100.0),
        [
            ChromeHit::Address,
            ChromeHit::ActivateTab(0),
            ChromeHit::ActivateTab(1),
            ChromeHit::ActivateTab(2),
            ChromeHit::NewTab,
        ]
    );
    // Only the active tab and the one under the pointer can be closed.
    let right = Insets::BROWSER.left - 26.0;
    let closable: Vec<_> = hits_down(&mut chrome, right)
        .into_iter()
        .filter(|hit| matches!(hit, ChromeHit::CloseTab(_)))
        .collect();
    assert_eq!(closable, [ChromeHit::CloseTab(1)]);
    assert_eq!(chrome.hit_test(Insets::BROWSER.left + 50.0, 300.0), None);
}

#[test]
fn essentials_are_tiles_in_rows_of_three_above_the_tabs() {
    let mut state = props(3, 1);
    state.tabs[0].pinning = Pinning::Pinned;
    state.tabs[2].pinning = Pinning::Possible;
    state.essentials = vec![TabLabel::for_site("https://a.com/"); 4];
    let mut chrome = shown(state);
    // Below a button of the window and the address.
    assert_eq!(
        hits_down(&mut chrome, 40.0)[2..],
        [
            ChromeHit::Essential(0),
            ChromeHit::Essential(3),
            ChromeHit::ActivateTab(1),
            ChromeHit::ActivateTab(2),
            ChromeHit::NewTab,
        ]
    );
    assert!(hits_down(&mut chrome, 210.0).contains(&ChromeHit::Essential(2)));
    // The buttons to add and remove one show up under the pointer.
    let mut found = Vec::new();
    for y in 0..SIZE.1 {
        for x in [70.0, 200.0] {
            chrome.point_at(Some((x, y as f32)));
            found.extend(chrome.hit_test(x, y as f32));
        }
    }
    assert!(found.contains(&ChromeHit::Unpin(0)));
    assert!(found.contains(&ChromeHit::PinTab(2)));
    assert!(!found.contains(&ChromeHit::PinTab(1)));
}

#[test]
fn buttons_that_would_do_nothing_are_off() {
    let across = |chrome: &mut ChromeRenderer| {
        let hits = (0..248).filter_map(|x| chrome.hit_test(x as f32, 24.0));
        let mut hits: Vec<_> = hits.collect();
        hits.dedup();
        hits
    };
    let window = [
        ChromeHit::CloseWindow,
        ChromeHit::MinimizeWindow,
        ChromeHit::MaximizeWindow,
    ];
    let mut state = props(1, 0);
    let hits = across(&mut shown(state.clone()));
    assert_eq!(hits, [&window[..], &[ChromeHit::Reload]].concat());
    state.can_go_back = true;
    state.can_go_forward = true;
    let hits = across(&mut shown(state));
    let page = [ChromeHit::Back, ChromeHit::Forward, ChromeHit::Reload];
    assert_eq!(hits, [window, page].concat());
}

#[test]
fn a_long_list_of_tabs_scrolls_to_the_active_one() {
    let mut chrome = shown(props(40, 0));
    let last = ChromeHit::ActivateTab(39);
    assert!(!hits_down(&mut chrome, 100.0).contains(&last));
    chrome.show(props(40, 39), Insets::BROWSER, SIZE, &identity());
    assert!(hits_down(&mut chrome, 100.0).contains(&last));

    // The list stays where it is when something else changes.
    assert!(chrome.scroll_tabs(-400.0));
    let before = hits_down(&mut chrome, 100.0);
    assert!(!before.contains(&last));
    let mut changed = props(40, 39);
    changed.can_go_back = true;
    chrome.show(changed, Insets::BROWSER, SIZE, &identity());
    assert_eq!(hits_down(&mut chrome, 100.0), before);
    assert!(chrome.scroll_tabs(-9000.0));
    assert!(!chrome.scroll_tabs(-10.0));
}

#[test]
fn the_address_panel_is_over_the_page_while_typing() {
    let mut state = props(1, 0);
    let mut chrome = shown(state.clone());
    let middle = (SIZE.0 as f32 / 2.0, 150.0);
    assert_eq!(chrome.hit_test(middle.0, middle.1), None);
    state.url_edit = Some(TextEdit::new("wikipedia.o"));
    chrome.show(state.clone(), Insets::BROWSER, SIZE, &identity());
    let hit = chrome.hit_test(middle.0, middle.1);
    assert_eq!(hit, Some(ChromeHit::AddressPanel));
    // What is next to it stays within reach.
    assert_eq!(chrome.hit_test(100.0, 60.0), Some(ChromeHit::Address));
    state.url_edit = None;
    chrome.show(state, Insets::BROWSER, SIZE, &identity());
    assert_eq!(chrome.hit_test(middle.0, middle.1), None);
}

#[test]
fn addresses_put_the_host_first() {
    // The page of a new tab has no address that is of use to anyone.
    assert_eq!(Address::new("aurora://local").host, "");
    let parts = |url: &str| {
        let address = Address::new(url);
        (address.connection, address.host, address.rest)
    };
    let expected = |connection, host: &str, rest: &str| (connection, host.into(), rest.into());
    assert_eq!(
        parts("https://www.a.com/b?c=1"),
        expected(Connection::Encrypted, "a.com", "/b?c=1")
    );
    assert_eq!(
        parts("http://user:secret@a.com:8080/"),
        expected(Connection::Open, "a.com:8080", "")
    );
    assert_eq!(
        parts("file:///home/me/page.html"),
        expected(Connection::File, "page.html", "")
    );
    assert_eq!(parts("about:blank"), expected(Connection::Internal, "", ""));
}

#[test]
fn the_mouse_selects_in_the_address_panel() {
    let mut state = props(1, 0);
    state.url_edit = Some(TextEdit::new("example.com/path"));
    let mut chrome = shown(state);
    let y = 18.0 * SIZE.1 as f32 / 100.0 + 30.0;
    let far_left = (SIZE.0 as f32 / 2.0, y);
    let (anchor, focus) = chrome.press_address(far_left, 1, false).unwrap();
    assert_eq!(anchor, focus);
    let (from, to) = chrome.drag_address((0.0, y)).unwrap();
    assert_eq!((from, to), (anchor, 0));
    assert_eq!(chrome.press_address(far_left, 3, false), Some((0, 16)));
}

#[test]
fn tab_labels_prefer_the_title_and_fall_back_to_the_host() {
    let titled = label("  Page Title  ");
    assert_eq!(
        (titled.title.as_str(), titled.letter.as_str()),
        ("Page Title", "E")
    );
    let untitled = crate::html::Parser::new("<body>hi</body>").parse_document();
    let label = TabLabel::new("https://example.com/x", &untitled);
    assert_eq!(label.title, "example.com");
}
