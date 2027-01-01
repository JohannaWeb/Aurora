use blitz_dom::{BaseDocument, DocumentConfig, FontContext};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};

use crate::dom::{NodePtr, Page};
use crate::identity::Identity;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use super::BlitzDocument;
use super::net::{AuroraNetProvider, NetResourceState};
use super::paint::catch_stylo_panic;

/// The system's fonts, for one document. All documents share the font files
/// that are loaded, which takes longer than laying out a small page. Fonts
/// that a page brings along are only added to its own copy of the list.
pub(crate) fn fonts() -> FontContext {
    static FONTS: LazyLock<Mutex<FontContext>> = LazyLock::new(|| {
        let mut fonts = FontContext::default();
        fonts.source_cache.make_shared();
        let bullets = peniko::Blob::new(Arc::new(blitz_dom::BULLET_FONT));
        fonts.collection.register_fonts(bullets, None);
        Mutex::new(fonts)
    });
    FONTS.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

impl BlitzDocument {
    fn config(
        base_url: Option<&str>,
        identity: &Identity,
        width: u32,
        height: u32,
        net_state: Arc<NetResourceState>,
    ) -> DocumentConfig {
        DocumentConfig {
            font_ctx: Some(fonts()),
            base_url: base_url.map(|s| s.to_string()),
            viewport: Some(Viewport::new(width, height, 1.0, ColorScheme::Light)),
            net_provider: Some(AuroraNetProvider::new(identity, base_url, net_state)),
            ..Default::default()
        }
    }

    /// A document that no script works on.
    pub fn try_from_html(
        html: &str,
        base_url: Option<&str>,
        identity: &Identity,
        width: u32,
        height: u32,
    ) -> Option<Self> {
        let net_state = Arc::new(NetResourceState::default());
        let config = Self::config(base_url, identity, width, height, net_state.clone());
        let inner = catch_stylo_panic("constructing Blitz document", || {
            HtmlDocument::from_html(html, config).into_inner()
        })?;
        let page = Page::without_script(inner);
        let mut document = Self::new(page, net_state, base_url, identity, (width, height));
        document.resolve_inner().then_some(document)
    }

    /// Draws the page whose document is `dom` from now on. Its nodes move to a
    /// document that can be drawn, where script finds them from then on.
    pub fn try_from_dom(
        dom: &NodePtr,
        base_url: Option<&str>,
        identity: &Identity,
        width: u32,
        height: u32,
    ) -> Option<Self> {
        let page = Page::of(dom)?;
        let net_state = Arc::new(NetResourceState::default());
        let config = Self::config(base_url, identity, width, height, net_state.clone());
        page.show(catch_stylo_panic("constructing Blitz document", || {
            BaseDocument::new(config)
        })?);
        let mut document = Self::new(page, net_state, base_url, identity, (width, height));
        document.resolve_inner().then_some(document)
    }

    /// Makes all styles and boxes anew, for when the renderer broke off in the
    /// middle of a change or can't paint what it has. The nodes stay the same,
    /// and so do the scroll position, what is typed, and what script did to
    /// stylesheets. Layout generations keep counting up so that cached frames
    /// are not reused.
    pub fn rebuild(&mut self, width: u32, height: u32) -> bool {
        let net_state = Arc::new(NetResourceState::default());
        let base_url = self.base_url.as_ref().map(url::Url::as_str);
        let config = Self::config(base_url, &self.identity, width, height, net_state.clone());
        let next = catch_stylo_panic("constructing Blitz document", || BaseDocument::new(config));
        let Some(next) = next else {
            return false;
        };
        let scroll_y = self.viewport_scroll_y();
        let sheets = self.changed_sheets();
        let moved = self.page.show(next);

        self.net_state = net_state;
        self.viewport_size = (width, height);
        self.healthy = true;
        self.consecutive_panics = 0;
        self.video_image_handles.clear();
        self.pending_gpu_video_frames.clear();
        self.latest_video_frames.clear();
        self.field_drag = None;
        let shown_fields = std::mem::take(&mut self.shown_fields).into_iter();
        self.shown_fields = shown_fields
            .filter_map(|(id, shown)| Some((*moved.get(&id)?, shown)))
            .collect();
        self.change_sheets_again(sheets);
        self.set_scroll_y(scroll_y);
        if self.page.is_damaged() {
            // It broke off on the way in as well, and would do so every time
            self.healthy = false;
        }
        self.resolve_inner()
    }

    fn new(
        page: Page,
        net_state: Arc<NetResourceState>,
        base_url: Option<&str>,
        identity: &Identity,
        viewport_size: (u32, u32),
    ) -> Self {
        Self {
            page,
            identity: identity.clone(),
            base_url: base_url.and_then(|url| url::Url::parse(url).ok()),
            net_state,
            created: crate::clock::now(),
            layout_generation: 0,
            viewport_size,
            needs_resolve: false,
            healthy: true,
            consecutive_panics: 0,
            video_image_handles: HashMap::new(),
            pending_gpu_video_frames: HashMap::new(),
            latest_video_frames: HashMap::new(),
            shown_fields: BTreeMap::new(),
            field_drag: None,
            scripted_sheets: Default::default(),
        }
    }
}
