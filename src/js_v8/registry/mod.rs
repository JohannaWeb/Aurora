mod layout;
mod nodes;
mod render_sync;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use crate::dom::NodePtr;
use crate::fetch::{Initiator, Mode, RedirectMode};

type ComputedStyleKey = (usize, Option<crate::blitz_document::ComputedPseudo>, bool);

pub(super) struct NodeRegistry {
    pub(super) nodes: RefCell<BTreeMap<u32, NodePtr>>,
    /// Reverse map: Rc pointer address → node ID.
    reverse_nodes: RefCell<BTreeMap<usize, u32>>,
    pub(super) frames: RefCell<BTreeMap<u32, Rc<super::runtime::frames::Frame>>>,
    pub(super) frame_requests: RefCell<BTreeMap<u32, crate::fetch::http::frame::FrameLoad>>,
    pub(super) parsed_frames: RefCell<BTreeSet<u32>>,
    pub(super) pending_frames: RefCell<Vec<u32>>,
    /// Frames that wait for the scripts before them.
    pub(super) parser_frames: RefCell<VecDeque<super::runtime::parser_frames::Step>>,
    pub(super) frame_loads: RefCell<Vec<(u32, std::rc::Weak<super::runtime::frames::Frame>)>>,
    /// The workers this window made, while they run.
    pub(super) workers: RefCell<BTreeMap<u32, super::worker::Worker>>,
    wrappers: RefCell<BTreeMap<u32, v8::Global<v8::Object>>>,
    /// Whether this window's frame was removed or has another page now.
    pub(super) discarded: Cell<bool>,
    /// `window.status`.
    pub(super) status: RefCell<String>,
    /// When the user last pressed something in this window.
    pub(super) last_activation: Cell<Option<std::time::Instant>>,
    /// The live collections script holds (see `collections`).
    pub(super) collections: RefCell<super::collections::Live>,
    /// Shared object templates, built on first use (see `templates`).
    pub(super) templates:
        RefCell<BTreeMap<super::templates::TemplateKind, v8::Global<v8::ObjectTemplate>>>,
    pub(super) interface_prototypes: RefCell<BTreeMap<&'static str, v8::Global<v8::Object>>>,
    pub(super) next_id: RefCell<u32>,
    dirty: RefCell<DirtyState>,
    // Outer `RefCell` (not `Rc<RefCell>`): the whole registry is already shared
    // as `Rc<NodeRegistry>`, so a per-field `Rc` adds nothing. The *inner*
    // `Rc<RefCell<T>>` is the genuinely shared handle (set via
    // `set_render_document` from the pipeline, which keeps its own clone).
    render_document: RefCell<Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>>,
    /// Has the stylesheets script makes if there is no `render_document`.
    unrendered_styles: RefCell<Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>>,
    pub(super) document: RefCell<Option<NodePtr>>,
    /// `MutationObserver` instances by observer id (callback + observer object).
    pub(super) mo_observers: RefCell<BTreeMap<u32, super::mutation_observer::MoObserver>>,
    /// Active `observe()` registrations and their pending records.
    pub(super) mo_entries: RefCell<Vec<super::mutation_observer::MoEntry>>,
    /// Monotonic id source for MutationObservers (kept separate from node ids).
    mo_next: RefCell<u32>,
    /// `window.performance` clock origin and User Timing entries.
    pub(super) performance: RefCell<super::performance::PerformanceState>,
    /// Cached `getComputedStyle` targets keyed by `(node_ptr, pseudo, valid)`
    /// -> table index, without holding a back-reference to `NodeRegistry`.
    computed_style_ids: RefCell<BTreeMap<ComputedStyleKey, u32>>,
    computed_style_targets: RefCell<Vec<super::style_class::computed_style::ComputedStyleTarget>>,
    /// Native mirror of the JS `customElements` registry (Phase 1 of the native
    /// custom-element-reaction plan). Populated from `customElements.define`.
    pub(super) scoped_registries:
        RefCell<BTreeMap<u32, Option<super::runtime::scoped_elements::Selection>>>,
    pub(super) ce_registry: Rc<super::custom_elements::CeRegistry>,
    /// The document's focused element (`document.activeElement`), if any.
    pub(super) focused: RefCell<Option<NodePtr>>,
    /// Whether keys typed now would go to this page (`document.hasFocus()`).
    pub(super) system_focus: std::cell::Cell<bool>,
    /// `document.readyState`: "loading", "interactive" or "complete".
    pub(in crate::js_v8) ready_state: std::cell::Cell<&'static str>,
    /// `document.currentScript`: the script element being run, if any.
    pub(in crate::js_v8) current_script: RefCell<Option<NodePtr>>,
    /// The page's text fields: their values, selections and events.
    pub(super) editing: super::editing::State,
    /// Dirty checkedness of `<input type=checkbox|radio>` elements by node id;
    /// others fall back to their `checked` attribute.
    pub(super) input_checked: RefCell<BTreeMap<u32, bool>>,
    /// How far the viewport is scrolled, in CSS pixels.
    pub(super) scroll: std::cell::Cell<(f64, f64)>,
    /// Script scrolled the viewport and the window has not taken it yet; until
    /// it does, the window's own position does not overwrite `scroll`.
    pub(super) scroll_requested: std::cell::Cell<bool>,
    /// The viewport scrolled since `scroll` was last fired.
    pub(super) scroll_event_pending: std::cell::Cell<bool>,
    /// The viewport size last seen by `tick`, to detect resizes.
    pub(super) last_viewport: std::cell::Cell<Option<(f32, f32)>>,
    /// The layout and scroll position intersections were last checked at;
    /// `None` after an `observe()`.
    pub(super) intersections_checked: std::cell::Cell<Option<(u64, (f64, f64))>>,
    /// Whether script has ever observed an intersection.
    pub(super) observes_intersections: std::cell::Cell<bool>,
    /// Layout generation the ResizeObserver observations were last checked
    /// against; `None` forces a check.
    pub(super) resizes_checked: std::cell::Cell<Option<u64>>,
    pub(super) observes_resizes: std::cell::Cell<bool>,
    /// The `Attr` nodes script asked for, by the id of the element that has
    /// the attribute.
    pub(super) attr_nodes: RefCell<BTreeMap<u32, Vec<NodePtr>>>,
    /// Images script set `src` on or asked about, by node id.
    pub(super) images: RefCell<BTreeMap<u32, super::image_load::ImageState>>,
    /// Promises `img.decode()` returned that wait for their image.
    pub(super) image_decodes: RefCell<Vec<super::image_decode::Decode>>,
    /// Connected `<link rel="stylesheet">` elements tracked for `load`/`error`.
    pub(super) links: RefCell<BTreeMap<u32, super::link_load::LinkState>>,
    /// Scripts page script created, until they ran.
    pub(super) scripts: RefCell<super::script_load::Scripts>,
    /// A navigation requested by script (location, form submission), for the
    /// window to perform.
    pub(super) pending_navigation: RefCell<Option<String>>,
    /// The document's URL (`location`, `document.URL`).
    pub(super) url: RefCell<url::Url>,
    /// An initial about:blank frame inherits its creator's base and origin
    /// while keeping its own document URL.
    pub(super) creator_url: Option<url::Url>,
    pub(super) is_child_frame: bool,
    /// The navigable's target name (`window.name`); `None` once a frame was
    /// removed and has no navigable.
    pub(super) target_name: RefCell<Option<String>>,
    pub(super) startup_scripts: RefCell<super::runtime::frame_scripts::StartupScripts>,
    pub(super) frame_policy: super::runtime::frame_policy::FramePolicy,
    pub(super) history: RefCell<super::history::HistoryState>,
    /// Cached `[SameObject]` `document.all` collection wrapper.
    pub(super) all_collection: RefCell<Option<v8::Global<v8::Object>>>,
    /// Per-instance streaming state for `TextDecoder`.
    pub(super) text_decoders: RefCell<Vec<super::text_encoding::DecoderState>>,
    /// Pending callbacks and presented-frame counts keyed by `<video>` DOM node id.
    pub(super) video_frame_callbacks:
        RefCell<BTreeMap<u32, super::media_source::frame_callbacks::VideoFrameCallbacks>>,
    /// Active MSE playback engines keyed by `<video>`/`<audio>` DOM node id.
    pub(super) media_players: RefCell<BTreeMap<u32, crate::media::mse::MseMediaPlayer>>,
    pub(super) media: super::media_element::MediaElements,
    /// Pending window fullscreen state transition requested by page script
    /// (`Element.requestFullscreen` / `Document.exitFullscreen`).
    pub(super) pending_fullscreen: std::cell::Cell<Option<bool>>,
    /// When set, the native insertion path enqueues custom-element lifecycle
    /// reactions (connected/disconnected/attributeChanged) and the JS shim's
    /// upgrade path defers connectedCallback to the native trampoline. Default
    /// ON since the Polymer orchestration migrated into the trampoline
    /// (validated at parity on real YouTube); set env
    /// `AURORA_NATIVE_CE_REACTIONS=0` to fall back to the JS-shim-driven path.
    /// Active capability policy enforced for script network and resource loads.
    pub(super) capabilities: RefCell<crate::identity::Capabilities>,
    /// Owning profile context isolating cookies, HTTP cache, and Web Storage.
    pub(super) profile: crate::fetch::profile::ProfileContext,
    /// `Cell` so it can be toggled deterministically (tests).
    pub(super) native_ce_reactions: std::cell::Cell<bool>,
}

impl NodeRegistry {
    pub(super) fn origin_url(&self) -> url::Url {
        if self.frame_policy.opaque_origin {
            return url::Url::parse("about:blank").expect("opaque origin URL");
        }
        self.creator_url
            .clone()
            .unwrap_or_else(|| self.url.borrow().clone())
    }

    /// Who asks when script of this page or worker makes a request.
    pub(super) fn script_initiator(&self, mode: Mode, redirect: RedirectMode) -> Initiator {
        Initiator::script(Some(self.origin_url().as_str()), mode, redirect)
    }

    pub(super) fn base_url(&self) -> url::Url {
        let url = self.url.borrow();
        if url.scheme() == "blob" {
            return url.clone();
        }
        self.creator_url.clone().unwrap_or_else(|| url.clone())
    }

    #[cfg(test)]
    pub(super) fn new() -> Self {
        Self::with_profile(crate::fetch::profile::ProfileContext::shared_default())
    }

    pub(super) fn with_profile(profile: crate::fetch::profile::ProfileContext) -> Self {
        Self {
            nodes: RefCell::new(BTreeMap::new()),
            reverse_nodes: RefCell::new(BTreeMap::new()),
            frames: RefCell::default(),
            frame_requests: RefCell::default(),
            parsed_frames: RefCell::default(),
            pending_frames: RefCell::default(),
            parser_frames: RefCell::default(),
            frame_loads: RefCell::default(),
            workers: RefCell::default(),
            wrappers: RefCell::new(BTreeMap::new()),
            discarded: Cell::default(),
            status: RefCell::default(),
            last_activation: Cell::default(),
            collections: RefCell::default(),
            templates: RefCell::new(BTreeMap::new()),
            interface_prototypes: RefCell::new(BTreeMap::new()),
            next_id: RefCell::new(1),
            dirty: RefCell::new(DirtyState::default()),
            render_document: RefCell::new(None),
            unrendered_styles: RefCell::default(),
            document: RefCell::new(None),
            mo_observers: RefCell::new(BTreeMap::new()),
            mo_entries: RefCell::new(Vec::new()),
            mo_next: RefCell::new(1),
            performance: RefCell::new(super::performance::PerformanceState::new()),
            computed_style_ids: RefCell::new(BTreeMap::new()),
            computed_style_targets: RefCell::new(Vec::new()),
            scoped_registries: RefCell::default(),
            ce_registry: Rc::default(),
            focused: RefCell::new(None),
            system_focus: std::cell::Cell::new(false),
            ready_state: std::cell::Cell::new("loading"),
            current_script: RefCell::new(None),
            editing: Default::default(),
            input_checked: RefCell::new(BTreeMap::new()),
            scroll: std::cell::Cell::new((0.0, 0.0)),
            scroll_requested: std::cell::Cell::new(false),
            scroll_event_pending: std::cell::Cell::new(false),
            last_viewport: std::cell::Cell::new(None),
            intersections_checked: std::cell::Cell::new(None),
            observes_intersections: std::cell::Cell::new(false),
            resizes_checked: std::cell::Cell::new(None),
            observes_resizes: std::cell::Cell::new(false),
            attr_nodes: RefCell::default(),
            images: RefCell::new(BTreeMap::new()),
            image_decodes: RefCell::default(),
            links: RefCell::new(BTreeMap::new()),
            scripts: RefCell::new(super::script_load::Scripts::default()),
            pending_navigation: RefCell::new(None),
            creator_url: None,
            is_child_frame: false,
            target_name: RefCell::new(Some(String::new())),
            startup_scripts: RefCell::default(),
            frame_policy: Default::default(),
            url: RefCell::new(url::Url::parse("about:blank").expect("about:blank parses")),
            history: RefCell::new(super::history::HistoryState::default()),
            all_collection: RefCell::new(None),
            text_decoders: RefCell::new(Vec::new()),
            video_frame_callbacks: RefCell::default(),
            media_players: RefCell::new(BTreeMap::new()),
            media: Default::default(),
            pending_fullscreen: std::cell::Cell::new(None),
            capabilities: RefCell::new(crate::identity::Capabilities::all()),
            profile,
            native_ce_reactions: std::cell::Cell::new(native_ce_reactions_default(
                std::env::var("AURORA_NATIVE_CE_REACTIONS").ok().as_deref(),
            )),
        }
    }
}

#[derive(Default)]
struct DirtyState {
    style: bool,
    layout: bool,
}

/// Resolve the `AURORA_NATIVE_CE_REACTIONS` env var to the flag's initial
/// value: on unless explicitly opted out with `0`/`false`/`off`.
fn native_ce_reactions_default(var: Option<&str>) -> bool {
    !matches!(var, Some("0") | Some("false") | Some("off"))
}

#[cfg(test)]
mod tests {
    use super::native_ce_reactions_default;

    #[test]
    fn native_ce_reactions_default_on_with_explicit_opt_out() {
        assert!(native_ce_reactions_default(None));
        assert!(native_ce_reactions_default(Some("1")));
        assert!(native_ce_reactions_default(Some("")));
        assert!(!native_ce_reactions_default(Some("0")));
        assert!(!native_ce_reactions_default(Some("false")));
        assert!(!native_ce_reactions_default(Some("off")));
    }
}
