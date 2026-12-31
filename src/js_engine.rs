use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use crate::dom::NodePtr;
use crate::render::SnapshotRebuildReason;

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
                let _ = (dom, render_document, capabilities);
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
#[cfg_attr(not(any(feature = "v8", test)), allow(dead_code))]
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

/// Narrow scheduler interface driven by [`crate::runner::event_loop::FrameScheduler`]
/// and the headless boot pump. A scheduler test double implements only this trait
/// without needing tab, V8, input, or navigation setup.
pub(crate) trait EventLoopScheduler {
    /// Run what is due at `now`: queued events, messages and timers. Once
    /// `until` has passed, the timers that are left wait for the next call, but
    /// every window runs at least one.
    fn run_tasks(&mut self, now: Instant, until: Option<Instant>) -> bool;
    /// [`Self::run_tasks`], all of them.
    #[cfg(test)]
    fn tick(&mut self, now: Instant) -> bool {
        self.run_tasks(now, None)
    }
    /// Deliver any pending `MutationObserver` records to their callbacks.
    fn deliver_mutation_records(&mut self) -> bool;
    fn has_animation_frame_callbacks(&self) -> bool;
    fn drain_animation_frame_callbacks(&mut self, now: Instant) -> bool;
    /// Starts a frame at `now` for CSS animations and transitions. Returns
    /// whether any is running, which needs a new style and frame.
    fn advance_animations(&mut self, _now: Instant) -> bool {
        false
    }
    /// Whether a CSS animation or transition is running.
    fn is_animating(&self) -> bool {
        false
    }
    /// Recompute style and layout for the current document.
    fn perform_style_and_layout(&mut self) -> bool;
    fn take_needs_reflow(&mut self) -> bool;
    fn next_deadline(&self) -> Option<Instant>;
    /// Whether an image, stylesheet, or script load that script can observe is still in flight.
    fn has_pending_loads(&self) -> bool;
    /// Whether one of the page's workers may still have something to say. It
    /// wakes a window when it does.
    fn has_busy_workers(&self) -> bool {
        false
    }
    /// Whether any `<video>`/`<audio>` element is actively playing or decoding frames.
    fn has_active_media(&self) -> bool;
    /// When [`Self::advance_media`] has something to do, unless something
    /// changes before that. `None` without active media.
    fn next_media_deadline(&self, now: Instant) -> Option<Instant>;
    /// Advance media playback clocks, upload newly decoded video frames into
    /// Blitz, and deliver `timeupdate`/`resize`/`ended` events.
    fn advance_media(&mut self, now: Instant) -> bool;
}

/// UI input dispatch interface implemented by the JS runtime.
pub(crate) trait InputDispatcher {
    /// A primary-button click on `node` at viewport coordinates: the pointer
    /// and mouse down/up events, then `click`. Returns whether page script
    /// ran (so the caller redraws).
    #[cfg(test)]
    fn dispatch_click(&mut self, node: &NodePtr, client_x: f32, client_y: f32) -> bool;

    /// Primary-button press on `node` at viewport coordinates: `pointerdown`,
    /// `mousedown`, and what that does: focus, and the caret in a text field.
    /// It is the `clicks`th press in a row there. Returns whether page script
    /// ran.
    fn dispatch_mouse_down(
        &mut self,
        node: &NodePtr,
        client_x: f32,
        client_y: f32,
        modifiers: u32,
        clicks: u32,
    ) -> bool;

    /// Primary-button release on `release_node` followed by `click` and
    /// activation on `click_node` (if press and release share a target tree).
    fn dispatch_mouse_up_and_click(
        &mut self,
        release_node: &NodePtr,
        click_node: Option<&NodePtr>,
        client_x: f32,
        client_y: f32,
        modifiers: u32,
        clicks: u32,
    ) -> bool;

    /// The pointer moved with the button held that went down in a text field:
    /// selects to there. Returns whether there is something new to show.
    fn drag_selection(&mut self, client_x: f32, client_y: f32) -> bool;

    /// The pointer moved from over `from` to over `to` (`None`: off the
    /// page), at viewport coordinates: the over/out and enter/leave events
    /// when the element changes, then `pointermove` and `mousemove`.
    /// Returns whether page script ran.
    fn dispatch_pointer_move(
        &mut self,
        from: Option<&NodePtr>,
        to: Option<&NodePtr>,
        client_x: f32,
        client_y: f32,
        modifiers: u32,
    ) -> bool;

    /// A key press or release, delivered to the focused element (or body):
    /// keydown/keypress/keyup, and for a focused text control the edit and
    /// its `input` event.
    fn dispatch_key(&mut self, key: &KeyInput) -> KeyOutcome;
}

/// Document URL and session history interface implemented by the JS runtime.
pub(crate) trait NavigationHost {
    /// A navigation page script requested (location, form submission) since
    /// the last call, for the window to perform.
    fn take_pending_navigation(&mut self) -> Option<String>;

    /// Set the URL of the document being loaded (`location`, `document.URL`).
    fn set_document_url(&mut self, url: &str);

    /// The document's current URL, as the address bar shows it.
    fn document_url(&self) -> Option<String>;

    /// A traversal past the document's own session history entries, by that
    /// many documents, that page script requested since the last call.
    fn take_pending_traversal(&mut self) -> Option<i32>;

    /// The document's current URL, which `pushState` and fragment
    /// navigations change, and how many of the tab's entries after the
    /// document's it still has (a new entry drops them).
    fn session_history_position(&mut self) -> Option<(String, usize)>;

    /// Whether the tab's session history has entries before and after the
    /// current one, the document's own included.
    fn can_traverse_history(&self) -> (bool, bool);

    /// Tell the document how many of the tab's session history entries are
    /// before and after its own (for `history.length`).
    fn set_session_history_around(&mut self, before: usize, after: usize);

    /// Traverse the session history by `delta` as `history.go(delta)` does:
    /// through the document's own entries first. Returns false when the
    /// document cannot, and the window should traverse by documents itself.
    fn history_go(&mut self, delta: i32) -> bool;
}

pub(crate) trait JsRuntime: EventLoopScheduler + InputDispatcher + NavigationHost {
    fn execute(&mut self, script: &str) -> Result<(), String>;
    /// Runs a page script, named `url` in stack traces and error events:
    /// its own URL if external, the document's if inline.
    fn execute_script_at(&mut self, script: &str, url: &str) -> Result<(), String>;
    fn set_current_script(&mut self, script: Option<&NodePtr>);

    fn set_render_document(
        &mut self,
        render_document: Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>,
    );

    fn clear_dirty_bits(&mut self);
    fn has_dirty_bits(&self) -> bool;
    fn take_snapshot_rebuild_reason(&mut self) -> Option<SnapshotRebuildReason>;

    /// Whether keys go to the page: the window is active and the address bar
    /// is not being edited. Fires `focus` or `blur` when it changes.
    fn set_system_focus(&mut self, focused: bool);

    /// How far the window has scrolled the page, in CSS pixels.
    fn set_scroll_position(&mut self, x: f64, y: f64);

    /// Where page script scrolled the viewport (`window.scrollTo` and
    /// friends) since the last call, for the window to follow.
    fn take_scroll_request(&mut self) -> Option<(f64, f64)>;

    /// Pending fullscreen transition requested by page script (`Some(true)` to
    /// enter borderless fullscreen, `Some(false)` to exit).
    fn take_fullscreen_request(&mut self) -> Option<bool>;

    /// Notify page script that the user exited fullscreen from the browser
    /// window (e.g. Escape / F11 / tab switch) so `document.fullscreenElement`
    /// clears and `fullscreenchange` fires.
    fn exit_fullscreen(&mut self);

    /// Dispatch a media action (`playpause`, `play`, `pause`, `stop`,
    /// `nexttrack`, `previoustrack`, `seekbackward`, `seekforward`,
    /// `seekbackward10`, `seekforward10`, `mute`, `volumeup`, `volumedown`,
    /// `fullscreen`) to `navigator.mediaSession` or the active media element.
    /// Returns `true` when handled.
    fn trigger_media_action(&mut self, action: &str) -> bool;

    fn fire_dom_content_loaded(&mut self);
    fn fire_load(&mut self);
    /// Runs `node`, an `async` script of the page's markup, once it has loaded.
    fn run_async_script(&mut self, node: &NodePtr, load: crate::blitz_document::TextLoad);
    /// Fires `load` once the `async` scripts have run. That is now if there
    /// are none left, or else from the event loop.
    fn fire_load_after_scripts(&mut self);
    /// Whether that is still to come.
    fn awaits_load(&self) -> bool;
    fn has_ready_work(&self, now: Instant) -> bool;
}
