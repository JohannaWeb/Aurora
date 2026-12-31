mod essentials;
mod frame;
mod navigation;
pub(super) mod render;
mod shown;
#[cfg(test)]
mod shown_tests;
mod site_icon;
mod tabs;
#[cfg(test)]
pub(super) mod tests;

use std::cell::LazyCell;
use std::sync::Arc;
use std::time::Instant;
use vello::util::{RenderContext, RenderSurface};
use vello::{Renderer, Scene};
use winit::window::Window;

use self::render::LastGoodSceneState;
use super::chrome::{ChromeRenderer, TabLabel};
use super::glass::Glass;
use super::input::WindowInput;
use super::insets::Insets;
use crate::fetch::FetchedDocument;
use crate::media::gpu_yuv::GpuVideoCompositor;
use crate::render::ViewportSize;
use crate::runner::event_loop::FrameScheduler;
use crate::text_edit::TextEdit;

pub(super) struct PendingNavigation {
    pub(super) generation: u64,
    pub(super) url: String,
    pub(super) scroll_y: f64,
    pub(super) receiver: std::sync::mpsc::Receiver<Result<FetchedDocument, String>>,
}

/// One browser tab: its page state plus per-tab view state. Each tab owns its
/// own JS runtime (and thus its own V8 isolate); `V8Runtime` keeps isolates
/// un-entered at rest, so tabs can be closed (dropped) in any order.
pub(super) struct Tab {
    pub(super) input: WindowInput,
    pub(super) scheduler: FrameScheduler,
    pub(super) scroll_y: f64,
    pub(super) history: super::session_history::SessionHistory,
    pub(super) nav_generation: u64,
    pub(super) pending_navigation: Option<PendingNavigation>,
    frame_cache: LastGoodSceneState,
    /// Cached tab label and DOM telemetry so 30/60fps video playback
    /// does not walk thousands of DOM nodes on every frame.
    chrome_label: TabLabel,
    icon: site_icon::SiteIcon,
    /// The address of the essential that this tab belongs to.
    essential: Option<String>,
    chrome_diagnostics: String,
    pub(super) chrome_dirty: bool,
    pub(super) chrome_refreshed: Option<Instant>,
    /// Cached Blitz content scene keyed by `(blitz_doc_ptr, width, height, scroll_y_bits, layout_gen)`
    /// so steady-state GPU video frames skip `blitz_paint::paint_scene` completely.
    cached_content_scene: Option<Scene>,
    cached_content_key: Option<shown::ContentKey>,
    /// What the bar showed in the last frame.
    shown_bar: Option<shown::BarKey>,
    /// The document and layout that `chrome_dirty` accounts for.
    bar_state: Option<(usize, u64)>,
}

impl Tab {
    pub(super) fn new(input: WindowInput) -> Self {
        Self {
            history: super::session_history::SessionHistory::new(input.base_url.as_deref()),
            scheduler: FrameScheduler::new(crate::clock::now()),
            input,
            scroll_y: 0.0,
            nav_generation: 0,
            pending_navigation: None,
            frame_cache: LastGoodSceneState::default(),
            chrome_label: TabLabel::default(),
            icon: site_icon::SiteIcon::default(),
            essential: None,
            chrome_diagnostics: String::new(),
            chrome_dirty: true,
            chrome_refreshed: None,
            cached_content_scene: None,
            cached_content_key: None,
            shown_bar: None,
            bar_state: None,
        }
    }
}

pub(super) struct AuroraApp {
    /// Open tabs; never empty. Only the active tab is ticked and painted —
    /// background tabs are effectively suspended until re-activated.
    pub(super) tabs: Vec<Tab>,
    pub(super) active: usize,
    essentials: essentials::Essentials,
    /// URL of the initial page, offered as a link on new-tab pages.
    home_url: Option<String>,
    /// Loads the graphics driver, so only when there is a window to paint.
    pub(super) context: LazyCell<RenderContext>,
    pub(super) renderers: Vec<Option<Renderer>>,
    pub(super) gpu_video: Vec<Option<GpuVideoCompositor>>,
    pub(super) surface: Option<RenderSurface<'static>>,
    pub(super) window: Option<Arc<Window>>,
    pub(super) mouse_x: f64,
    pub(super) mouse_y: f64,
    pub(super) modifiers: winit::keyboard::ModifiersState,
    pub(super) chrome: ChromeRenderer,
    pub(super) glass: Glass,
    /// `Some(buffer)` while the address bar has keyboard focus. Window-level
    /// rather than per-tab: switching tabs drops an in-progress edit, like
    /// mainstream browsers.
    pub(super) url_edit: Option<TextEdit>,
    /// The button is held that went down on what is being typed.
    pub(super) selecting_address: bool,
    /// Active tab index, DOM node, and client coordinates where a primary press landed.
    pub(super) pressed_page_target: Option<(usize, crate::dom::NodePtr, f32, f32)>,
    /// Tells double clicks from single ones.
    pub(super) clicks: crate::window::app_handler::Clicks,
    /// The page node the pointer was last over, for boundary events.
    pub(super) hovered_page_node: Option<crate::dom::NodePtr>,
    /// True while the window is in borderless fullscreen (via Fullscreen API or F11).
    pub(super) fullscreen: bool,
    /// Whether the desktop sends this window the keyboard.
    pub(super) window_focused: bool,
}

impl AuroraApp {
    pub(super) fn new(input: WindowInput) -> Self {
        let home_url = input.base_url.clone();
        Self {
            tabs: vec![Tab::new(input)],
            active: 0,
            essentials: essentials::Essentials::default(),
            home_url,
            context: LazyCell::new(RenderContext::new),
            renderers: Vec::new(),
            gpu_video: Vec::new(),
            surface: None,
            window: None,
            mouse_x: 0.0,
            mouse_y: 0.0,
            modifiers: winit::keyboard::ModifiersState::default(),
            chrome: ChromeRenderer::default(),
            glass: Glass::default(),
            url_edit: None,
            selecting_address: false,
            pressed_page_target: None,
            clicks: Default::default(),
            hovered_page_node: None,
            fullscreen: false,
            window_focused: false,
        }
    }

    /// With the essentials of the user's profile, on the user's desktop.
    pub(super) fn with_profile(input: WindowInput) -> Self {
        let essentials = essentials::Essentials::of_profile(&input.identity.did);
        Self {
            essentials,
            glass: Glass::of_desktop(),
            ..Self::new(input)
        }
    }

    /// Room around the page.
    pub(super) fn insets(&self) -> Insets {
        if self.fullscreen {
            Insets::NONE
        } else {
            Insets::BROWSER
        }
    }

    pub(super) fn page_size(&self) -> ViewportSize {
        self.insets().page_size(*self.input().viewport.borrow())
    }

    pub(super) fn set_fullscreen(&mut self, enter: bool) {
        if self.fullscreen == enter {
            return;
        }
        self.fullscreen = enter;
        if enter {
            self.url_edit = None;
        }
        if let Some(window) = &self.window {
            let mode = enter.then_some(winit::window::Fullscreen::Borderless(None));
            window.set_fullscreen(mode);
        }
        self.tab_mut().cached_content_key = None;
        self.tab_mut().chrome_dirty = true;
        if let Some(surface) = self.surface.as_ref() {
            let (w, h) = (surface.config.width, surface.config.height);
            self.reflow(w, h);
        }
        self.request_redraw();
    }

    pub(super) fn sync_fullscreen(&mut self) {
        let req = self
            .input_mut()
            .runtime
            .as_mut()
            .and_then(|rt| rt.take_fullscreen_request());
        if let Some(enter) = req {
            self.set_fullscreen(enter);
        }
    }

    pub(super) fn exit_fullscreen_for_navigation_or_tab_switch(&mut self) {
        if !self.fullscreen {
            return;
        }
        if let Some(rt) = self.input_mut().runtime.as_mut() {
            rt.exit_fullscreen();
        }
        self.set_fullscreen(false);
    }

    pub(super) fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub(super) fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub(super) fn input(&self) -> &WindowInput {
        &self.tabs[self.active].input
    }

    pub(super) fn input_mut(&mut self) -> &mut WindowInput {
        &mut self.tabs[self.active].input
    }
}
