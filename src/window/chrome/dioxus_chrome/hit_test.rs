/// Tab-strip geometry, shared between the generated CSS and click hit-testing
/// so the strip that is painted and the strip that responds to clicks can never
/// drift apart. All values are CSS pixels within the chrome band.
pub(super) const TAB_STRIP_LEFT: f64 = 150.0;
/// Tabs are this wide while there is room, then share what there is.
pub(super) const TAB_MAX_WIDTH: f64 = 200.0;
pub(super) const TAB_GAP: f64 = 6.0;
pub(super) const TAB_TOP: f64 = 7.0;
pub(super) const TAB_HEIGHT: f64 = 22.0;
/// Right-edge slice of each tab that acts as its close button.
pub(super) const TAB_CLOSE_WIDTH: f64 = 18.0;
/// Tabs narrower than this have no close button, or it would be all of them.
const TAB_MIN_CLOSABLE_WIDTH: f64 = 72.0;
pub(super) const NEW_TAB_WIDTH: f64 = 22.0;
/// Space reserved right of the tab strip for the identity.
const TAB_STRIP_RIGHT_INSET: f64 = 60.0;

/// URL bar geometry (row 2), shared like the tab strip's.
pub(super) const URLBAR_LEFT: f64 = 96.0;
pub(super) const URLBAR_TOP: f64 = 42.0;
pub(super) const URLBAR_HEIGHT: f64 = 24.0;
/// Space reserved right of the URL bar for the diagnostics readout.
pub(super) const URLBAR_RIGHT_INSET: f64 = 200.0;

/// Where the tabs of a window are.
#[derive(Debug, Clone, Copy)]
pub(super) struct TabStrip {
    tab_count: usize,
    /// From one tab's left edge to the next one's.
    pitch: f64,
}

impl TabStrip {
    pub(super) fn new(tab_count: usize, window_width: f64) -> Self {
        let room = window_width - TAB_STRIP_LEFT - NEW_TAB_WIDTH - TAB_STRIP_RIGHT_INSET;
        let pitch = room / tab_count.max(1) as f64;
        Self {
            tab_count,
            pitch: pitch.clamp(1.0, TAB_MAX_WIDTH + TAB_GAP),
        }
    }

    pub(super) fn tab_left(&self, index: usize) -> f64 {
        TAB_STRIP_LEFT + index as f64 * self.pitch
    }

    pub(super) fn tab_width(&self) -> f64 {
        (self.pitch - TAB_GAP).max(1.0)
    }

    pub(super) fn has_close_buttons(&self) -> bool {
        self.tab_width() >= TAB_MIN_CLOSABLE_WIDTH
    }

    pub(super) fn new_tab_left(&self) -> f64 {
        self.tab_left(self.tab_count)
    }
}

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
/// bar of a window that is `width` wide.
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
    let strip = TabStrip::new(tab_count, width);
    for i in 0..tab_count {
        let left = strip.tab_left(i);
        let right = left + strip.tab_width();
        if (left..right).contains(&x) {
            return Some(
                if strip.has_close_buttons() && x >= right - TAB_CLOSE_WIDTH {
                    ChromeHit::CloseTab(i)
                } else {
                    ChromeHit::ActivateTab(i)
                },
            );
        }
    }
    let plus_left = strip.new_tab_left();
    if (plus_left..plus_left + NEW_TAB_WIDTH).contains(&x) {
        return Some(ChromeHit::NewTab);
    }
    None
}
