/// Tab-strip geometry, shared between the generated CSS and click hit-testing
/// so the strip that is painted and the strip that responds to clicks can never
/// drift apart. All values are CSS pixels within the chrome band.
pub(super) const TAB_STRIP_LEFT: f64 = 150.0;
pub(super) const TAB_WIDTH: f64 = 136.0;
pub(super) const TAB_GAP: f64 = 6.0;
pub(super) const TAB_TOP: f64 = 7.0;
pub(super) const TAB_HEIGHT: f64 = 22.0;
/// Right-edge slice of each tab that acts as its close button.
pub(super) const TAB_CLOSE_WIDTH: f64 = 18.0;
pub(super) const NEW_TAB_WIDTH: f64 = 22.0;
pub(super) const TAB_LABEL_MAX_CHARS: usize = 14;

/// URL bar geometry (row 2). Like the tab strip, these constants feed both the
/// generated CSS and the click hit-test.
pub(super) const URLBAR_LEFT: f64 = 96.0;
pub(super) const URLBAR_TOP: f64 = 42.0;
pub(super) const URLBAR_HEIGHT: f64 = 24.0;
/// Space reserved right of the URL bar for the diagnostics readout.
pub(super) const URLBAR_RIGHT_INSET: f64 = 180.0;

const BACK_LEFT: f64 = 10.0;
const FORWARD_LEFT: f64 = 34.0;
const RELOAD_LEFT: f64 = 58.0;
const RELOAD_RIGHT: f64 = 84.0;

/// What a click inside the chrome band landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::window) enum ChromeHit {
    ActivateTab(usize),
    CloseTab(usize),
    NewTab,
    Back,
    Forward,
    Reload,
    UrlBar,
}

/// Hit-test a click at chrome-local coordinates against the tab strip and URL
/// bar. `width` is the window width, which fixes the URL bar's right edge.
pub(in crate::window) fn chrome_hit_test(
    x: f64,
    y: f64,
    tab_count: usize,
    width: f64,
) -> Option<ChromeHit> {
    if (URLBAR_TOP..URLBAR_TOP + URLBAR_HEIGHT).contains(&y) {
        if (BACK_LEFT..FORWARD_LEFT).contains(&x) {
            return Some(ChromeHit::Back);
        }
        if (FORWARD_LEFT..RELOAD_LEFT).contains(&x) {
            return Some(ChromeHit::Forward);
        }
        if (RELOAD_LEFT..RELOAD_RIGHT).contains(&x) {
            return Some(ChromeHit::Reload);
        }
        if (URLBAR_LEFT..(width - URLBAR_RIGHT_INSET).max(URLBAR_LEFT)).contains(&x) {
            return Some(ChromeHit::UrlBar);
        }
    }
    if !(TAB_TOP..TAB_TOP + TAB_HEIGHT).contains(&y) {
        return None;
    }
    for i in 0..tab_count {
        let left = TAB_STRIP_LEFT + i as f64 * (TAB_WIDTH + TAB_GAP);
        if (left..left + TAB_WIDTH).contains(&x) {
            return Some(if x >= left + TAB_WIDTH - TAB_CLOSE_WIDTH {
                ChromeHit::CloseTab(i)
            } else {
                ChromeHit::ActivateTab(i)
            });
        }
    }
    let plus_left = TAB_STRIP_LEFT + tab_count as f64 * (TAB_WIDTH + TAB_GAP);
    if (plus_left..plus_left + NEW_TAB_WIDTH).contains(&x) {
        return Some(ChromeHit::NewTab);
    }
    None
}
