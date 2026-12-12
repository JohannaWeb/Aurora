use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use crate::css::Stylesheet;
use crate::dom::NodePtr;
use crate::layout::{LayoutTree, ViewportSize};
use crate::window::SnapshotRebuildReason;

/// Which JS engine backend to construct.
///
/// Aurora now ships a single JavaScript backend: V8. This enum stays as a small
/// seam so call sites do not need to name the concrete runtime directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EngineKind {
    V8,
}

impl EngineKind {
    /// Unset, unsupported, or legacy engine names all fall back to V8.
    pub(crate) fn from_env() -> Self {
        match std::env::var("AURORA_JS_ENGINE").as_deref() {
            Ok("v8") => Self::V8,
            Ok(other) => {
                log::warn!("[JS] unsupported AURORA_JS_ENGINE={other:?}; using v8");
                Self::V8
            }
            _ => Self::default_compiled(),
        }
    }

    /// The engine to use when none is explicitly requested.
    pub(crate) fn default_compiled() -> Self {
        Self::V8
    }
}

/// Dependency-injection seam: every place that needs a JS runtime asks this
/// factory instead of naming the concrete runtime type.
pub(crate) fn create_runtime(
    kind: EngineKind,
    dom: &NodePtr,
    render_document: Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>,
    capabilities: crate::identity::Capabilities,
) -> Result<Box<dyn JsRuntime>, String> {
    match kind {
        EngineKind::V8 => {
            #[cfg(feature = "v8")]
            {
                Ok(Box::new(crate::js_v8::V8Runtime::with_capabilities(
                    dom.clone(),
                    render_document,
                    capabilities,
                )))
            }
            #[cfg(not(feature = "v8"))]
            {
                let _ = capabilities;
                Err("V8 backend not compiled in (build with --features v8)".to_string())
            }
        }
    }
}

/// Common interface implemented by the JavaScript backend.
///
/// All methods take `&mut self` so the trait is object-safe and can be stored as
/// `Box<dyn JsRuntime>` without any generic parameters leaking into callers.
/// A key event from the window, in DOM terms.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeyInput {
    /// DOM `key`: the character produced, or a named key ("Enter").
    pub(crate) key: String,
    /// DOM `code`: the physical key ("KeyA").
    pub(crate) code: String,
    /// Legacy `keyCode`/`which`.
    pub(crate) key_code: u32,
    /// Text the key inserts, if any.
    pub(crate) text: Option<String>,
    pub(crate) shift: bool,
    pub(crate) ctrl: bool,
    pub(crate) alt: bool,
    pub(crate) meta: bool,
    /// Key release (`keyup`) rather than press.
    pub(crate) released: bool,
}

/// What a key event did on the page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct KeyOutcome {
    /// The page cancelled the key's default action.
    pub(crate) default_prevented: bool,
    /// The key went to a focused text control, which owns it.
    pub(crate) editable_target: bool,
}

pub(crate) trait JsRuntime {
    fn execute(&mut self, script: &str) -> Result<(), String>;
    fn set_current_script(&mut self, script: Option<&NodePtr>);

    fn set_shared_state(
        &mut self,
        layout_tree: Rc<RefCell<LayoutTree>>,
        stylesheet: Rc<RefCell<Stylesheet>>,
        viewport: Rc<RefCell<ViewportSize>>,
    );

    fn set_render_document(
        &mut self,
        _render_document: Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>,
    ) {
    }

    fn clear_dirty_bits(&mut self);
    fn has_dirty_bits(&self) -> bool;
    fn take_needs_reflow(&mut self) -> bool;
    fn take_snapshot_rebuild_reason(&mut self) -> Option<SnapshotRebuildReason> {
        None
    }

    fn tick(&mut self, now: Instant) -> bool;
    fn drain_animation_frame_callbacks(&mut self, now: Instant) -> bool;

    /// Recompute style and layout for the current document.
    /// Returns true if any work was performed.
    fn perform_style_and_layout(&mut self) -> bool {
        false
    }

    /// Paint the current frame.
    /// Returns true if any work was performed.
    fn perform_paint(&mut self) -> bool {
        false
    }

    /// Deliver any pending `MutationObserver` records to their callbacks.
    /// Returns true if any were delivered (so the event-loop pump keeps going).
    /// Backends that drain observers internally (or lack them) keep the default.
    fn deliver_mutation_records(&mut self) -> bool {
        false
    }

    /// How far the window has scrolled the page, in CSS pixels.
    fn set_scroll_position(&mut self, _x: f64, _y: f64) {}

    /// Where page script scrolled the viewport (`window.scrollTo` and
    /// friends) since the last call, for the window to follow.
    fn take_scroll_request(&mut self) -> Option<(f64, f64)> {
        None
    }

    /// Pending fullscreen transition requested by page script (`Some(true)` to
    /// enter borderless fullscreen, `Some(false)` to exit).
    fn take_fullscreen_request(&mut self) -> Option<bool> {
        None
    }

    /// Notify page script that the user exited fullscreen from the browser
    /// window (e.g. Escape / F11 / tab switch) so `document.fullscreenElement`
    /// clears and `fullscreenchange` fires.
    fn exit_fullscreen(&mut self) {}

    /// Dispatch a media action (`playpause`, `play`, `pause`, `stop`,
    /// `nexttrack`, `previoustrack`, `seekbackward`, `seekforward`,
    /// `seekbackward10`, `seekforward10`, `mute`, `volumeup`, `volumedown`,
    /// `fullscreen`) to `navigator.mediaSession` or the active media element.
    /// Returns `true` when handled.
    fn trigger_media_action(&mut self, _action: &str) -> bool {
        false
    }

    /// Whether an image or script load that script can observe is still in
    /// flight; the next `tick` after it arrives fires its event.
    fn has_pending_loads(&self) -> bool {
        false
    }

    /// Whether any `<video>`/`<audio>` element is actively playing or decoding frames.
    fn has_active_media(&self) -> bool {
        false
    }

    /// Advance media playback clocks, upload newly decoded video frames into
    /// Blitz, and deliver `timeupdate`/`resize`/`ended` events. Returns `true`
    /// when a redraw is needed (without forcing a full DOM reflow).
    fn advance_media(&mut self, _now: Instant) -> bool {
        false
    }

    fn dispatch_event(&mut self, node: &NodePtr, event_type: &str) -> bool;

    /// A primary-button click on `node` at viewport coordinates: the pointer
    /// and mouse down/up events, then `click`. Returns whether page script
    /// ran (so the caller redraws).
    fn dispatch_click(&mut self, node: &NodePtr, _client_x: f32, _client_y: f32) -> bool {
        self.dispatch_event(node, "click")
    }

    /// Primary-button press on `node` at viewport coordinates: `pointerdown`,
    /// `mousedown`, and click focus. Returns whether page script ran.
    fn dispatch_mouse_down(
        &mut self,
        node: &NodePtr,
        _client_x: f32,
        _client_y: f32,
        _modifiers: u32,
    ) -> bool {
        self.dispatch_event(node, "mousedown")
    }

    /// Primary-button release on `release_node` followed by `click` and
    /// activation on `click_node` (if press and release share a target tree).
    fn dispatch_mouse_up_and_click(
        &mut self,
        release_node: &NodePtr,
        click_node: Option<&NodePtr>,
        client_x: f32,
        client_y: f32,
        _modifiers: u32,
    ) -> bool {
        if let Some(target) = click_node {
            return self.dispatch_click(target, client_x, client_y);
        }
        self.dispatch_event(release_node, "mouseup")
    }

    /// A key press or release, delivered to the focused element (or body):
    /// keydown/keypress/keyup, and for a focused text control the edit and
    /// its `input` event.
    fn dispatch_key(&mut self, _key: &KeyInput) -> KeyOutcome {
        KeyOutcome::default()
    }

    /// A navigation page script requested (location, form submission) since
    /// the last call, for the window to perform.
    fn take_pending_navigation(&mut self) -> Option<String> {
        None
    }

    /// Set the URL of the document being loaded (`location`, `document.URL`).
    fn set_document_url(&mut self, _url: &str) {}

    /// The document's current URL, as the address bar shows it.
    fn document_url(&self) -> Option<String> {
        None
    }

    /// A traversal past the document's own session history entries, by that
    /// many documents, that page script requested since the last call.
    fn take_pending_traversal(&mut self) -> Option<i32> {
        None
    }

    /// The document's current URL, which `pushState` and fragment
    /// navigations change, and how many of the tab's entries after the
    /// document's it still has (a new entry drops them).
    fn session_history_position(&mut self) -> Option<(String, usize)> {
        None
    }

    /// Tell the document how many of the tab's session history entries are
    /// before and after its own (for `history.length`).
    fn set_session_history_around(&mut self, _before: usize, _after: usize) {}

    /// Traverse the session history by `delta` as `history.go(delta)` does:
    /// through the document's own entries first. Returns false when the
    /// document cannot, and the window should traverse by documents itself.
    fn history_go(&mut self, _delta: i32) -> bool {
        false
    }
    fn fire_dom_content_loaded(&mut self);
    fn fire_load(&mut self);

    fn next_deadline(&self) -> Option<Instant>;
    fn has_animation_frame_callbacks(&self) -> bool;
    fn has_ready_work(&self, now: Instant) -> bool;
}
