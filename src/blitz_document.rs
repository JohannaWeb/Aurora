use anyrender::PaintScene;
use anyrender_vello::VelloScenePainter;
use blitz_dom::{Attribute, BaseDocument, DocumentConfig, DocumentMutator, NodeId};
use blitz_html::HtmlDocument;
use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request};
use blitz_traits::shell::{ColorScheme, Viewport};
use markup5ever::{LocalName, QualName, local_name, namespace_prefix, ns};
use vello::Scene;

use crate::dom::{Node, NodePtr, ShadowTreeBackend};
use crate::identity::Identity;
use crate::media::gpu_yuv::PendingGpuVideoFrame;
use crate::media::mse::DecodedVideoFrame;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::{self, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

type NetCallback = Box<dyn FnOnce(Bytes, bool) + Send>;

type InFlightKey = (String, String);

/// Profile-scoped in-flight request coalescing for Blitz subresources.
///
/// Only active requests live here; completed bodies and freshness policy are
/// owned exclusively by `crate::fetch::cache` so `no-store`, expiry, 304
/// revalidation, and retry-after-failure all behave consistently.
static IN_FLIGHT: OnceLock<Mutex<BTreeMap<InFlightKey, Vec<NetCallback>>>> = OnceLock::new();

fn in_flight() -> std::sync::MutexGuard<'static, BTreeMap<InFlightKey, Vec<NetCallback>>> {
    IN_FLIGHT
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

const BLITZ_FETCH_WORKERS: usize = 6;

type FetchJob = Box<dyn FnOnce() + Send + 'static>;

/// Bounded worker pool for off-thread Blitz subresource fetches so a document
/// with hundreds of images/stylesheets never spawns unbounded OS threads.
fn dispatch_blitz_fetch(job: FetchJob) {
    static TX: OnceLock<std::sync::mpsc::Sender<FetchJob>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<FetchJob>();
        let rx = Arc::new(Mutex::new(rx));
        for idx in 0..BLITZ_FETCH_WORKERS {
            let rx = Arc::clone(&rx);
            let _ = std::thread::Builder::new()
                .name(format!("aurora-blitz-fetch-{idx}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let guard = rx.lock().unwrap_or_else(PoisonError::into_inner);
                            guard.recv()
                        };
                        match job {
                            Ok(job) => job(),
                            Err(_) => break,
                        }
                    }
                });
        }
        tx
    });
    if let Err(err) = tx.send(job) {
        (err.0)();
    }
}

/// Calls `done` with `(bytes, ok)` (empty bytes and `false` if it failed).
/// Capability checks always run before coalescing or transport I/O so an active
/// peer request never bypasses policy, and completed results/failures are never
/// pinned outside `crate::fetch::cache`.
fn request_bytes(url: String, identity: &Identity, done: NetCallback) {
    if let Err(err) = crate::fetch::authorize_url(&url, &identity.capabilities) {
        eprintln!("blitz fetch denied: {url}: {err}");
        done(Bytes::new(), false);
        return;
    }
    let key = (identity.did.clone(), url.clone());
    {
        let mut active = in_flight();
        if let Some(waiting) = active.get_mut(&key) {
            waiting.push(done);
            return;
        }
        active.insert(key.clone(), vec![done]);
    }
    let identity = identity.clone();
    let fetch = move || {
        let (bytes, ok) = match crate::fetch::fetch_shared_bytes(&url, &identity) {
            Ok(shared) => (Bytes::from_owner(shared), true),
            Err(e) => {
                eprintln!("blitz fetch: {url}: {e}");
                (Bytes::new(), false)
            }
        };
        let waiting = in_flight().remove(&key).unwrap_or_default();
        for done in waiting {
            done(bytes.clone(), ok);
        }
    };
    // Script can observe when resources arrive, so a replay must not depend
    // on how fast a thread is. Its bytes come from disk.
    if crate::fetch::replay::start_time_ms().is_some() {
        fetch();
    } else {
        dispatch_blitz_fetch(Box::new(fetch));
    }
}

/// How an image load ended: its natural size, or `None` if it failed.
type ImageOutcome = Option<(u32, u32)>;

/// A script's source on its way, or why it could not be fetched.
#[derive(Clone)]
pub struct TextLoad(std::sync::Arc<Mutex<Option<Result<String, String>>>>);

impl TextLoad {
    pub fn is_finished(&self) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    /// The result, once; `None` while loading.
    pub fn take(&self) -> Option<Result<String, String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// An image load script can observe.
#[derive(Clone)]
pub struct ImageLoad(std::sync::Arc<Mutex<Option<ImageOutcome>>>);

impl ImageLoad {
    /// `None` while loading.
    pub fn outcome(&self) -> Option<ImageOutcome> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_finished(&self) -> bool {
        self.outcome().is_some()
    }
}

/// A `<link rel="stylesheet">` load script can observe (`load` vs `error`).
#[derive(Clone)]
pub struct StylesheetLoad(std::sync::Arc<Mutex<Option<bool>>>);

impl StylesheetLoad {
    /// `None` while loading; `Some(true)` on success, `Some(false)` on failure.
    pub fn outcome(&self) -> Option<bool> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_finished(&self) -> bool {
        self.outcome().is_some()
    }
}

/// The size an encoded raster or SVG image declares.
fn encoded_image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let raster = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_dimensions().ok());
    raster.or_else(|| {
        let size = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?.size();
        Some((size.width().round() as u32, size.height().round() as u32))
    })
}

#[derive(Default)]
struct NetResourceState {
    in_flight: AtomicUsize,
    delivered: AtomicBool,
}

struct AuroraNetProvider {
    identity: Identity,
    state: Arc<NetResourceState>,
}

impl AuroraNetProvider {
    fn new(identity: &Identity, state: Arc<NetResourceState>) -> Arc<Self> {
        Arc::new(Self {
            identity: identity.clone(),
            state,
        })
    }
}

impl NetProvider for AuroraNetProvider {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.to_string();
        let resolved = url.clone();
        let state = self.state.clone();
        state.in_flight.fetch_add(1, Ordering::AcqRel);
        request_bytes(
            url,
            &self.identity,
            Box::new(move |bytes, _ok| {
                handler.bytes(resolved, bytes);
                state.delivered.store(true, Ordering::Release);
                state.in_flight.fetch_sub(1, Ordering::AcqRel);
            }),
        );
    }
}

const MAX_CONSECUTIVE_PANICS: u32 = 5;

/// Serializes Stylo style traversals across the whole process.
///
/// Stylo keeps its style-sharing cache in a thread-local `AtomicRefCell` on
/// each thread of its global style pool. Two documents resolving at the same
/// time on different threads can land on the same pool thread through rayon
/// work-stealing, and the second traversal panics with `already mutably
/// borrowed` (DioxusLabs/blitz#430). The windowed app resolves from a single
/// thread, so this lock is uncontended there; it is what lets tests build and
/// resolve documents in parallel while keeping the parallel traversal.
static STYLO_TRAVERSAL_LOCK: Mutex<()> = Mutex::new(());

#[cfg(any(test, debug_assertions))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorIntegrityError {
    pub operation: &'static str,
    pub legacy_node: Option<usize>,
    pub blitz_node: Option<NodeId>,
    pub message: String,
}

#[cfg(any(test, debug_assertions))]
impl MirrorIntegrityError {
    fn new(
        operation: &'static str,
        legacy_node: Option<usize>,
        blitz_node: Option<NodeId>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            operation,
            legacy_node,
            blitz_node,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MirrorMutationResult {
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MirrorMutationFailure {
    MissingMapping,
    SyncOperationFailed,
    DebugValidationFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorMutationTrace {
    pub op_id: u64,
    pub op_name: &'static str,
    pub legacy_node: Option<usize>,
    pub blitz_node: Option<NodeId>,
    pub parent: Option<usize>,
    pub child: Option<usize>,
    pub shadow_root: bool,
    pub result: MirrorMutationResult,
    pub failure: Option<MirrorMutationFailure>,
}

/// The descriptive fields a mirror sync op records the same way on both its
/// failure and success paths. Built once per op instead of being threaded
/// through two eight-argument telemetry calls. The reported `blitz_node` is
/// passed separately at each call site because it differs by phase (absent on a
/// missing-mapping failure) and by op (e.g. `sync_insert_before` resolves the
/// parent's id but reports the inserted child's). A few ops also record a
/// different `legacy_node` subject on failure than on success; those override
/// just that field on the failure path via `MirrorOp { legacy_node, ..op }`.
#[derive(Clone, Copy)]
struct MirrorOp {
    op_name: &'static str,
    legacy_node: Option<usize>,
    parent: Option<usize>,
    child: Option<usize>,
    shadow_root: bool,
}

impl MirrorOp {
    /// A mutation on a single node (attribute/text ops): the node is the
    /// subject, its parent is recorded for context, no `child`.
    fn for_node(op_name: &'static str, node: &NodePtr) -> Self {
        MirrorOp {
            op_name,
            legacy_node: Some(legacy_node_key(node)),
            parent: crate::dom::parent_ptr(node).map(|p| legacy_node_key(&p)),
            child: None,
            shadow_root: is_shadow_root_node(node),
        }
    }

    /// A mutation on a parent's whole child list (clear/replace children): the
    /// parent is both subject and parent context.
    fn for_parent(op_name: &'static str, parent: &NodePtr) -> Self {
        MirrorOp {
            op_name,
            legacy_node: Some(legacy_node_key(parent)),
            parent: Some(legacy_node_key(parent)),
            child: None,
            shadow_root: is_shadow_root_node(parent),
        }
    }
}

/// Border-box geometry of a DOM node from the Blitz/Stylo layout, in
/// document-relative (pre-scroll) coordinates. Backs the JS layout accessors.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LayoutMetrics {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The boxes ResizeObserver reports for an element, in CSS pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BoxSizes {
    pub border_box: (f32, f32),
    pub content_box: (f32, f32),
    /// Top-left padding: where the content box starts in the padding box.
    pub padding_offset: (f32, f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum PaintResult {
    PaintedCurrentFrame,
    PreservedLastGoodFrame,
    FailedRecoverable,
    FailedUnhealthy,
}

pub struct BlitzDocument {
    inner: BaseDocument,
    identity: Identity,
    base_url: Option<url::Url>,
    net_state: Arc<NetResourceState>,
    /// Counts successful layouts, so others can tell when geometry may have changed.
    layout_generation: u64,
    /// Unique generation identifying this render projection; rejects stale
    /// `RenderNodeId`s across snapshot replacements.
    snapshot_generation: u64,
    /// Last applied viewport dimensions in CSS pixels, to skip redundant updates.
    viewport_size: (u32, u32),
    /// Whether DOM, attribute, or viewport changes happened since the last resolve.
    needs_resolve: bool,
    healthy: bool,
    consecutive_panics: u32,
    next_mirror_op_id: u64,
    last_mirror_mutation: Option<MirrorMutationTrace>,
    legacy_to_blitz: BTreeMap<usize, NodeId>,
    blitz_to_legacy: BTreeMap<NodeId, NodePtr>,
    /// Stable placeholder `ImageData` (`Blob::id()`) per `<video>` node so GPU
    /// YUV texture overrides stay valid across steady-state video frames.
    video_image_handles: HashMap<NodeId, (u32, u32, peniko::ImageData)>,
    /// Latest video frames waiting to be uploaded to GPU YUV textures.
    pending_gpu_video_frames: HashMap<NodeId, PendingGpuVideoFrame>,
    /// Most recent decoded frame per `<video>` node (used by CPU screenshot fallback).
    latest_video_frames: HashMap<NodeId, DecodedVideoFrame>,
}

/// Pseudo-element targets supported by `getComputedStyle(elt, pseudoElt)`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum ComputedPseudo {
    Before,
    After,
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
            base_url: base_url.map(|s| s.to_string()),
            viewport: Some(Viewport::new(width, height, 1.0, ColorScheme::Light)),
            net_provider: Some(AuroraNetProvider::new(identity, net_state)),
            ..Default::default()
        }
    }

    #[allow(clippy::manual_filter)] // `resolve_inner` requires mutable ownership.
    pub fn try_from_html(
        html: &str,
        base_url: Option<&str>,
        identity: &Identity,
        width: u32,
        height: u32,
    ) -> Option<Self> {
        let net_state = Arc::new(NetResourceState::default());
        let config = Self::config(base_url, identity, width, height, net_state.clone());
        catch_stylo_panic("constructing Blitz document", || {
            let inner = HtmlDocument::from_html(html, config).into_inner();
            BlitzDocument {
                inner,
                identity: identity.clone(),
                base_url: base_url.and_then(|url| url::Url::parse(url).ok()),
                net_state,
                layout_generation: 0,
                snapshot_generation: next_snapshot_generation(),
                viewport_size: (width, height),
                needs_resolve: false,
                healthy: true,
                consecutive_panics: 0,
                next_mirror_op_id: 1,
                last_mirror_mutation: None,
                legacy_to_blitz: BTreeMap::new(),
                blitz_to_legacy: BTreeMap::new(),
                video_image_handles: HashMap::new(),
                pending_gpu_video_frames: HashMap::new(),
                latest_video_frames: HashMap::new(),
            }
        })
        .and_then(|mut doc| if doc.resolve_inner() { Some(doc) } else { None })
    }

    #[allow(clippy::manual_filter)] // `resolve_inner` requires mutable ownership.
    pub fn try_from_dom(
        dom: &NodePtr,
        base_url: Option<&str>,
        identity: &Identity,
        width: u32,
        height: u32,
    ) -> Option<Self> {
        let net_state = Arc::new(NetResourceState::default());
        let config = Self::config(base_url, identity, width, height, net_state.clone());
        catch_stylo_panic("constructing Blitz document from DOM", || {
            let mut inner = BaseDocument::new(config);
            let root_id = inner.root_node().id;
            let mut legacy_to_blitz = BTreeMap::new();
            let mut blitz_to_legacy = BTreeMap::new();
            {
                let mut mutator = inner.mutate();
                let mut maps = BlitzNodeMaps {
                    legacy_to_blitz: &mut legacy_to_blitz,
                    blitz_to_legacy: &mut blitz_to_legacy,
                };
                maps.legacy_to_blitz.insert(legacy_node_key(dom), root_id);
                maps.blitz_to_legacy.insert(root_id, dom.clone());
                append_dom_children(&mut mutator, root_id, dom, &ns!(html), &mut maps);
            }
            BlitzDocument {
                inner,
                identity: identity.clone(),
                base_url: base_url.and_then(|url| url::Url::parse(url).ok()),
                net_state,
                layout_generation: 0,
                snapshot_generation: next_snapshot_generation(),
                viewport_size: (width, height),
                needs_resolve: false,
                healthy: true,
                consecutive_panics: 0,
                next_mirror_op_id: 1,
                last_mirror_mutation: None,
                legacy_to_blitz,
                blitz_to_legacy,
                video_image_handles: HashMap::new(),
                pending_gpu_video_frames: HashMap::new(),
                latest_video_frames: HashMap::new(),
            }
        })
        .and_then(|mut doc| if doc.resolve_inner() { Some(doc) } else { None })
    }

    /// Walk up from the hit node looking for an `<a href="...">` ancestor.
    /// Coordinates are in document space (scroll already applied by the caller).
    pub fn hit_test_anchor(&self, x: f32, y: f32) -> Option<String> {
        let hit = self.inner.hit(x, y)?;
        let mut node_id = hit.node_id;
        loop {
            let node = self.inner.get_node(node_id)?;
            if node.data.is_element_with_tag_name(&local_name!("a"))
                && let Some(href) = node.data.attr(local_name!("href")) {
                    return Some(href.to_string());
                }
            node_id = node.parent?;
        }
    }

    pub fn set_viewport(&mut self, width: u32, height: u32) -> bool {
        // See resolve_inner: once unhealthy, skip the Stylo call so a resize
        // storm cannot re-trigger the upstream invalidation panic every frame.
        if !self.healthy {
            return false;
        }
        if self.viewport_size == (width, height) {
            return true;
        }
        let updated = catch_stylo_panic("updating Blitz viewport", || {
            self.inner
                .set_viewport(Viewport::new(width, height, 1.0, ColorScheme::Light));
        })
        .is_some();
        if updated {
            self.viewport_size = (width, height);
            self.consecutive_panics = 0;
            self.needs_resolve = true;
        } else {
            self.consecutive_panics += 1;
            if self.consecutive_panics >= MAX_CONSECUTIVE_PANICS {
                self.healthy = false;
            }
        }
        updated
    }

    pub fn blitz_node_id_for_dom(&self, node: &NodePtr) -> Option<NodeId> {
        self.legacy_to_blitz.get(&legacy_node_key(node)).copied()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn render_node_id(
        &self,
        node: &NodePtr,
    ) -> Option<crate::dom::change::RenderNodeId<NodeId>> {
        let raw = self.blitz_node_id_for_dom(node)?;
        Some(crate::dom::change::RenderNodeId::new(
            self.snapshot_generation,
            raw,
        ))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn resolve_render_node_id(
        &self,
        id: crate::dom::change::RenderNodeId<NodeId>,
    ) -> Result<NodeId, crate::dom::change::MirrorError> {
        id.raw_if_current(self.snapshot_generation)
            .ok_or(crate::dom::change::MirrorError::StaleRenderHandle)
    }

    /// Serializes this Blitz render tree into a normalized structural snapshot
    /// (tag names, sorted attributes, text content) independent of internal
    /// slab `NodeId`s so incremental mirrors can be proven equivalent to fresh
    /// projections.
    #[cfg(test)]
    pub(crate) fn normalized_structure_snapshot(&self) -> String {
        let mut out = String::new();
        self.write_normalized_node(self.inner.root_node().id, &mut out);
        out
    }

    #[cfg(test)]
    fn write_normalized_node(&self, node_id: NodeId, out: &mut String) {
        let Some(node) = self.inner.get_node(node_id) else {
            return;
        };
        if let Some(el) = node.data.downcast_element() {
            out.push('<');
            out.push_str(&el.name.local);
            let mut attrs: Vec<(&str, &str)> = el
                .attrs()
                .iter()
                .map(|a| (a.name.local.as_ref(), a.value.as_str()))
                .collect();
            attrs.sort_unstable();
            for (k, v) in attrs {
                out.push(' ');
                out.push_str(k);
                out.push_str("=\"");
                out.push_str(v);
                out.push('"');
            }
            out.push('>');
            for &child_id in &node.children {
                self.write_normalized_node(child_id, out);
            }
            out.push_str("</");
            out.push_str(&el.name.local);
            out.push('>');
        } else if let Some(text) = node.text_data() {
            out.push_str("#text(");
            out.push_str(&text.content);
            out.push(')');
        } else {
            for &child_id in &node.children {
                self.write_normalized_node(child_id, out);
            }
        }
    }

    pub fn perform_layout(&mut self) -> bool {
        self.resolve_inner()
    }

    /// Whether render-blocking resources (stylesheets linked from `<head>`)
    /// are still loading. They are applied on the next `perform_layout`.
    pub fn has_pending_critical_resources(&self) -> bool {
        self.inner.has_pending_critical_resources()
    }

    /// Whether Blitz has any resource fetch in flight.
    pub fn has_pending_resources(&self) -> bool {
        self.healthy && self.net_state.in_flight.load(Ordering::Acquire) > 0
    }

    /// Whether a resource fetch delivered bytes/bitmap to Blitz since the last
    /// resolve, so `perform_layout` should run to ingest and paint it.
    pub fn has_delivered_resources(&self) -> bool {
        self.healthy && self.net_state.delivered.load(Ordering::Acquire)
    }

    /// The vertical scroll offset currently applied to the Blitz viewport.
    pub fn viewport_scroll_y(&self) -> f64 {
        self.inner.viewport_scroll().y
    }

    pub fn last_mirror_mutation_trace(&self) -> Option<&MirrorMutationTrace> {
        self.last_mirror_mutation.as_ref()
    }

    #[cfg(any(test, debug_assertions))]
    #[allow(dead_code)]
    pub fn validate_mirror_integrity(&self) -> Result<(), MirrorIntegrityError> {
        self.validate_mirror_integrity_for("manual validation")
    }

    #[cfg(any(test, debug_assertions))]
    fn validate_mirror_integrity_for(
        &self,
        operation: &'static str,
    ) -> Result<(), MirrorIntegrityError> {
        for (legacy_id, blitz_id) in &self.legacy_to_blitz {
            let Some(dom_node) = self.blitz_to_legacy.get(blitz_id) else {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(*legacy_id),
                    Some(*blitz_id),
                    "legacy_to_blitz entry has no reverse blitz_to_legacy entry",
                ));
            };
            let actual_legacy_id = legacy_node_key(dom_node);
            if actual_legacy_id != *legacy_id {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(*legacy_id),
                    Some(*blitz_id),
                    format!("reverse map points at different legacy node {actual_legacy_id}"),
                ));
            }
            let Some(blitz_node) = self.inner.get_node(*blitz_id) else {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(*legacy_id),
                    Some(*blitz_id),
                    "mapped Blitz node no longer exists",
                ));
            };
            self.validate_mapped_node_state(
                operation, dom_node, *legacy_id, *blitz_id, blitz_node,
            )?;
        }

        for (blitz_id, dom_node) in &self.blitz_to_legacy {
            let legacy_id = legacy_node_key(dom_node);
            match self.legacy_to_blitz.get(&legacy_id) {
                Some(mapped_blitz_id) if mapped_blitz_id == blitz_id => {}
                Some(mapped_blitz_id) => {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(*blitz_id),
                        format!("reverse map points at Blitz node {mapped_blitz_id}"),
                    ));
                }
                None => {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(*blitz_id),
                        "blitz_to_legacy entry has no reverse legacy_to_blitz entry",
                    ));
                }
            }
            if self.inner.get_node(*blitz_id).is_none() {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(legacy_id),
                    Some(*blitz_id),
                    "reverse-mapped Blitz node no longer exists",
                ));
            }
        }

        Ok(())
    }

    #[cfg(any(test, debug_assertions))]
    fn validate_mapped_node_state(
        &self,
        operation: &'static str,
        dom_node: &NodePtr,
        legacy_id: usize,
        blitz_id: NodeId,
        blitz_node: &blitz_dom::Node,
    ) -> Result<(), MirrorIntegrityError> {
        match &*dom_node.borrow() {
            Node::Document { .. } => {
                if !matches!(blitz_node.data, blitz_dom::NodeData::Document(..))
                    && blitz_node.data.downcast_element().is_none()
                {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "legacy document maps to non-document/non-fragment Blitz node",
                    ));
                }
            }
            Node::Text(text) => match &blitz_node.data {
                blitz_dom::NodeData::Text(blitz_text) if blitz_text.content == text.content => {}
                blitz_dom::NodeData::Text(blitz_text) => {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        format!(
                            "text mismatch: legacy={:?} blitz={:?}",
                            text.content, blitz_text.content
                        ),
                    ));
                }
                _ => {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "legacy text node maps to non-text Blitz node",
                    ));
                }
            },
            Node::Comment(_) => {
                if !matches!(blitz_node.data, blitz_dom::NodeData::Comment { .. }) {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "legacy comment node maps to non-comment Blitz node",
                    ));
                }
            }
            Node::Element(el) if is_shadow_root_node(dom_node) => {
                let Some(blitz_el) = blitz_node.data.downcast_element() else {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "shadow root maps to non-element Blitz node",
                    ));
                };
                if &*blitz_el.name.local != "div" {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        format!(
                            "shadow root synthetic node is <{}>, expected <div>",
                            blitz_el.name.local
                        ),
                    ));
                }
                if blitz_node
                    .data
                    .attr(LocalName::from("data-aurora-shadow-root"))
                    != Some("true")
                {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "shadow root synthetic node is missing data-aurora-shadow-root=true",
                    ));
                }
                let Some(host) = crate::dom::parent_ptr(dom_node) else {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "shadow root has no legacy host parent",
                    ));
                };
                if let Some(host_id) = self.blitz_node_id_for_dom(&host)
                    && blitz_node.parent != Some(host_id) {
                        return Err(MirrorIntegrityError::new(
                            operation,
                            Some(legacy_id),
                            Some(blitz_id),
                            format!(
                                "shadow root parent mismatch: blitz={:?} expected={host_id}",
                                blitz_node.parent
                            ),
                        ));
                    }
                if let Node::Element(host_el) = &*host.borrow() {
                    let expected_host_tag = host_el.tag_name.as_str();
                    if blitz_node
                        .data
                        .attr(LocalName::from("data-aurora-shadow-host"))
                        != Some(expected_host_tag)
                    {
                        return Err(MirrorIntegrityError::new(
                            operation,
                            Some(legacy_id),
                            Some(blitz_id),
                            format!("shadow host marker mismatch: expected {expected_host_tag}"),
                        ));
                    }
                }
                let _ = el;
            }
            Node::Element(el) => {
                let Some(blitz_el) = blitz_node.data.downcast_element() else {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        "legacy element maps to non-element Blitz node",
                    ));
                };
                if &*blitz_el.name.local != el.tag_name.as_str() {
                    return Err(MirrorIntegrityError::new(
                        operation,
                        Some(legacy_id),
                        Some(blitz_id),
                        format!(
                            "tag mismatch: legacy=<{}> blitz=<{}>",
                            el.tag_name, blitz_el.name.local
                        ),
                    ));
                }
                let blitz_attrs = blitz_attrs_to_map(blitz_el);
                for (name, value) in &el.attributes {
                    if blitz_attrs.get(name) != Some(value) {
                        return Err(MirrorIntegrityError::new(
                            operation,
                            Some(legacy_id),
                            Some(blitz_id),
                            format!("attribute mismatch for {name:?}"),
                        ));
                    }
                }
                for name in blitz_attrs.keys() {
                    if !el.attributes.contains_key(name) {
                        return Err(MirrorIntegrityError::new(
                            operation,
                            Some(legacy_id),
                            Some(blitz_id),
                            format!("unexpected Blitz attribute {name:?}"),
                        ));
                    }
                }
            }
        }

        let expected_children = child_nodes_for_blitz(dom_node)
            .into_iter()
            .filter_map(|child| self.blitz_node_id_for_dom(&child))
            .collect::<Vec<_>>();
        // Blitz gives native input controls internal button/label/text children.
        // Those have no JS DOM counterparts; mapped children still must match.
        let native_input = matches!(&*dom_node.borrow(), Node::Element(el)
            if el.tag_name == "input" && matches!(el.attributes.get("type").map(String::as_str),
                Some("file" | "button" | "submit" | "reset")));
        let actual_children: Vec<_> = blitz_node.children.iter().copied()
            .filter(|id| !native_input || self.blitz_to_legacy.contains_key(id))
            .collect();
        if actual_children != expected_children {
            return Err(MirrorIntegrityError::new(
                operation,
                Some(legacy_id),
                Some(blitz_id),
                format!(
                    "child mapping mismatch for {}: blitz={:?} expected={expected_children:?}",
                    match &*dom_node.borrow() {
                        Node::Element(el) => el.tag_name.as_str(),
                        _ => "#node",
                    },
                    actual_children,
                ),
            ));
        }

        for child_id in &expected_children {
            let Some(child_node) = self.inner.get_node(*child_id) else {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(legacy_id),
                    Some(*child_id),
                    "mapped child Blitz node no longer exists",
                ));
            };
            if child_node.parent != Some(blitz_id) {
                return Err(MirrorIntegrityError::new(
                    operation,
                    Some(legacy_id),
                    Some(*child_id),
                    format!(
                        "child parent mismatch: child parent={:?} expected={blitz_id}",
                        child_node.parent
                    ),
                ));
            }
        }

        Ok(())
    }

    #[cfg(debug_assertions)]
    fn debug_validate_mirror_after(
        &self,
        operation: &'static str,
    ) -> Result<(), MirrorIntegrityError> {
        self.validate_mirror_integrity_for(operation)
            .map_err(|error| {
                log::error!(
                    "Blitz mirror integrity check failed after {}: {:?}",
                    operation,
                    error
                );
                error
            })
    }

    #[cfg(not(debug_assertions))]
    fn debug_validate_mirror_after(&self, _operation: &'static str) -> Result<(), ()> {
        Ok(())
    }

    fn record_mirror_mutation(
        &mut self,
        op: &MirrorOp,
        blitz_node: Option<NodeId>,
        result: MirrorMutationResult,
        failure: Option<MirrorMutationFailure>,
    ) {
        let trace = MirrorMutationTrace {
            op_id: self.next_mirror_op_id,
            op_name: op.op_name,
            legacy_node: op.legacy_node,
            blitz_node,
            parent: op.parent,
            child: op.child,
            shadow_root: op.shadow_root,
            result,
            failure,
        };
        self.next_mirror_op_id += 1;
        if matches!(
            std::env::var("AURORA_DEBUG_MIRROR_MUTATIONS").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
        ) {
            log::info!("Blitz mirror mutation trace: {:?}", trace);
        }
        self.last_mirror_mutation = Some(trace);
    }

    fn record_mirror_failure(&mut self, op: &MirrorOp, failure: MirrorMutationFailure) {
        self.record_mirror_mutation(op, None, MirrorMutationResult::Failed, Some(failure));
    }

    fn finish_mirror_mutation(&mut self, op: &MirrorOp, blitz_node: Option<NodeId>, updated: bool) {
        if updated {
            self.consecutive_panics = 0;
            self.needs_resolve = true;
            let validation_failed = self.debug_validate_mirror_after(op.op_name).is_err();
            self.record_mirror_mutation(
                op,
                blitz_node,
                if validation_failed {
                    MirrorMutationResult::Failed
                } else {
                    MirrorMutationResult::Succeeded
                },
                validation_failed.then_some(MirrorMutationFailure::DebugValidationFailed),
            );
        } else {
            self.record_mirror_mutation(
                op,
                blitz_node,
                MirrorMutationResult::Failed,
                Some(MirrorMutationFailure::SyncOperationFailed),
            );
        }
    }

    pub fn dom_node_for_blitz_id(&self, node_id: NodeId) -> Option<NodePtr> {
        self.blitz_to_legacy.get(&node_id).cloned()
    }

    pub fn collect_by_tag_dom(&self, tag: &str, start: &NodePtr) -> Option<Vec<NodePtr>> {
        let start_id = self.blitz_node_id_for_dom(start)?;
        let mut out = Vec::new();
        self.collect_by_tag_from_blitz(start_id, tag, start, &mut out);
        Some(out)
    }

    pub fn hit_test_dom_node(&self, x: f32, y: f32) -> Option<NodePtr> {
        let mut node_id = self.inner.hit(x, y)?.node_id;
        loop {
            if let Some(node) = self.blitz_to_legacy.get(&node_id) {
                return Some(node.clone());
            }
            node_id = self.inner.get_node(node_id)?.parent?;
        }
    }

    /// `document.elementFromPoint`: hit-tests a point given relative to the
    /// viewport. Points outside the viewport hit nothing.
    /// <https://drafts.csswg.org/cssom-view/#dom-document-elementfrompoint>
    pub fn hit_test_viewport_point(&self, x: f32, y: f32) -> Option<NodePtr> {
        let (width, height) = self.viewport_css_size();
        if !(0.0..=width).contains(&x) || !(0.0..=height).contains(&y) {
            return None;
        }
        let scroll = self.inner.viewport_scroll();
        self.hit_test_dom_node(x + scroll.x as f32, y + scroll.y as f32)
    }

    pub fn layout_generation(&self) -> u64 {
        self.layout_generation
    }

    /// Whether `node` is in the render tree and neither it nor an ancestor is
    /// `display: none`.
    pub fn is_rendered(&self, node: &NodePtr) -> bool {
        let Some(id) = self.blitz_node_id_for_dom(node) else {
            return false;
        };
        self.is_rendered_blitz_id(id)
    }

    fn is_rendered_blitz_id(&self, mut current: NodeId) -> bool {
        loop {
            let Some(blitz_node) = self.inner.get_node(current) else {
                return false;
            };
            if blitz_node.is_element()
                && blitz_node
                    .primary_styles()
                    .is_none_or(|style| style.clone_display().is_none())
            {
                return false;
            }
            let Some(parent) = blitz_node.parent else {
                return true;
            };
            current = parent;
        }
    }

    /// Re-runs Stylo style resolution and Taffy layout if DOM, attribute, or
    /// viewport changes happened since the last resolve.
    pub fn ensure_resolved(&mut self) -> bool {
        if self.needs_resolve || self.has_delivered_resources() {
            self.resolve_inner()
        } else {
            self.healthy
        }
    }

    /// Whether `name` is a web-exposed non-custom CSS property (longhand,
    /// shorthand, or enabled alias).
    pub fn is_exposed_non_custom_property(name: &str) -> bool {
        matches!(
            style::properties::PropertyId::parse_enabled_for_all_content(name),
            Ok(style::properties::PropertyId::NonCustom(_))
        )
    }

    /// Resolves and serializes a CSS property (longhand, shorthand, or custom
    /// `--*` property) for `node` (and optional `::before`/`::after` pseudo).
    pub fn computed_style_property(
        &mut self,
        node: &NodePtr,
        pseudo: Option<ComputedPseudo>,
        property: &str,
    ) -> Option<String> {
        let target_id = self.resolve_computed_target_id(node, pseudo)?;
        let _traversal = STYLO_TRAVERSAL_LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        catch_stylo_panic("resolving computed style property", || {
            self.inner.resolved_style_value(target_id, property)
        })
    }

    /// Lists all exposed computed CSS property names (longhands plus active
    /// custom properties) for `node` when it has computed styles.
    pub fn computed_style_property_names(
        &mut self,
        node: &NodePtr,
        pseudo: Option<ComputedPseudo>,
    ) -> Vec<String> {
        let Some(target_id) = self.resolve_computed_target_id(node, pseudo) else {
            return Vec::new();
        };
        let Some(blitz_node) = self.inner.get_node(target_id) else {
            return Vec::new();
        };
        let primary = blitz_node.primary_styles();
        if primary.is_none() {
            let _traversal = STYLO_TRAVERSAL_LOCK
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let display = catch_stylo_panic("checking computed style display", || {
                self.inner.resolved_style_value(target_id, "display")
            })
            .unwrap_or_default();
            if display.is_empty() {
                return Vec::new();
            }
        }

        static LONGHAND_NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
        let longhands = LONGHAND_NAMES.get_or_init(|| {
            style::properties::ShorthandId::All
                .longhands()
                .map(|id| id.name())
                .collect()
        });

        let mut names: Vec<String> = longhands.iter().map(|&n| n.to_string()).collect();
        if let Some(styles) = primary {
            let custom = styles.custom_properties();
            for (name, _) in custom.inherited.iter() {
                names.push(format!("--{name}"));
            }
            for (name, _) in custom.non_inherited.iter() {
                if custom.inherited.get(name).is_none() {
                    names.push(format!("--{name}"));
                }
            }
        }
        names
    }

    fn resolve_computed_target_id(
        &mut self,
        node: &NodePtr,
        pseudo: Option<ComputedPseudo>,
    ) -> Option<NodeId> {
        if !is_element_node(node) {
            return None;
        }
        let host_id = self.blitz_node_id_for_dom(node)?;
        self.ensure_resolved();
        let target_id = match pseudo {
            None => host_id,
            Some(ComputedPseudo::Before) => {
                self.inner.get_node(host_id)?.data.downcast_element()?.before?
            }
            Some(ComputedPseudo::After) => {
                self.inner.get_node(host_id)?.data.downcast_element()?.after?
            }
        };
        Some(target_id)
    }

    /// The viewport layout runs against, in CSS pixels.
    pub fn viewport_css_size(&self) -> (f32, f32) {
        self.inner.viewport().logical_size()
    }

    /// Parses `query` as a CSS media query list and evaluates it against the
    /// document's Stylo device, returning `(matches, serialized_media)`.
    pub fn matches_media_query(&mut self, query: &str) -> (bool, String) {
        if query.trim().is_empty() {
            return (true, String::new());
        }
        if has_disallowed_media_tokens(query) {
            return (false, "not all".to_string());
        }
        use style::shared_lock::ToCssWithGuard as _;
        use style::stylesheets::StylesheetInDocument as _;
        let css = format!("@media {query} {{\n}}");
        let sheet = self.inner.make_stylesheet(css, style::stylesheets::Origin::Author);
        let lock = self.inner.guard().clone();
        let guard = lock.read();
        let rules = sheet.contents(&guard).rules.read_with(&guard);
        let [style::stylesheets::CssRule::Media(rule)] = rules.0.as_slice() else {
            return (false, "not all".to_string());
        };
        let serialized = rule.to_css_string(&guard);
        let media = serialized
            .strip_prefix("@media ")
            .and_then(|s| s.strip_suffix(" {\n}"))
            .unwrap_or(query)
            .to_string();
        let media_list = rule.media_queries.read_with(&guard);
        let device = self.inner.stylist_device();
        let matches = media_list.evaluate(
            device,
            style::context::QuirksMode::NoQuirks,
            &mut style::stylesheets::CustomMediaEvaluator::none(),
        );
        (matches, media)
    }

    /// Fetches the script at `src`, resolved against the document's URL, as
    /// the document's identity.
    pub fn load_script(&self, src: &str) -> TextLoad {
        let load = TextLoad(Default::default());
        let url = match &self.base_url {
            Some(base) => base.join(src),
            None => url::Url::parse(src),
        };
        let url = match url {
            Ok(url) => String::from(url),
            Err(error) => {
                *load.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Err(error.to_string()));
                return load;
            }
        };
        log::info!(target: "aurora::net", "[NET] GET {url} (script)");
        let identity = self.identity.clone();
        let result = load.clone();
        let fetch = move || {
            let source = crate::fetch::fetch_string(&url, &identity).map_err(|error| error.to_string());
            *result.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(source);
        };
        // As for images: a replay must not depend on thread timing.
        if crate::fetch::replay::start_time_ms().is_some() {
            fetch();
        } else {
            std::thread::spawn(fetch);
        }
        load
    }

    /// Loads the image at `src`, resolved against the document's URL, through
    /// the cache the renderer uses.
    pub fn load_image(&self, src: &str) -> ImageLoad {
        let url = match &self.base_url {
            Some(base) => base.join(src),
            None => url::Url::parse(src),
        };
        let load = ImageLoad(Default::default());
        let Ok(url) = url else {
            *load.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(None);
            return load;
        };
        let result = load.clone();
        request_bytes(
            url.into(),
            &self.identity,
            Box::new(move |bytes, _ok| {
                *result.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(encoded_image_size(&bytes));
            }),
        );
        load
    }

    /// Loads the stylesheet at `href`, resolved against the document's URL,
    /// sharing the resource cache that Blitz uses to parse linked stylesheets.
    pub fn load_stylesheet(&self, href: &str) -> StylesheetLoad {
        let url = match &self.base_url {
            Some(base) => base.join(href),
            None => url::Url::parse(href),
        };
        let load = StylesheetLoad(Default::default());
        let Ok(url) = url else {
            *load.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(false);
            return load;
        };
        let result = load.clone();
        request_bytes(
            url.into(),
            &self.identity,
            Box::new(move |_bytes, ok| {
                *result.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(ok);
            }),
        );
        load
    }

    pub fn document_height(&self) -> f32 {
        let root = self.inner.root_element();
        document_bottom(root).max(root.final_layout().size.height)
    }

    /// Border-box geometry of `node` from the Blitz/Stylo layout that produced
    /// the current pixels. Position is document-relative (sum of taffy locations
    /// up the box tree), pre-scroll. Returns `None` if the node isn't mapped into
    /// the render tree. This is the authoritative source for JS layout accessors
    /// (`offsetWidth`, `getBoundingClientRect`, …) in normal Blitz mode.
    pub fn dom_node_layout_metrics(&self, node: &NodePtr) -> Option<LayoutMetrics> {
        let node_id = self.blitz_node_id_for_dom(node)?;
        let size = self.inner.get_node(node_id)?.final_layout().size;
        let (mut x, mut y) = (0.0_f32, 0.0_f32);
        let mut current = Some(node_id);
        while let Some(id) = current {
            let Some(n) = self.inner.get_node(id) else {
                break;
            };
            x += n.final_layout().location.x;
            y += n.final_layout().location.y;
            // A box's location is relative to its containing block: the
            // out-of-flow containing block for boxes Taffy hoists (absolute,
            // fixed), otherwise its layout parent. The DOM parent is wrong for
            // both hoisted boxes and children of anonymous blocks.
            current = n.containing_block();
        }
        Some(LayoutMetrics {
            x,
            y,
            width: size.width,
            height: size.height,
        })
    }

    /// Border-box geometry of `node` relative to the viewport, as
    /// `getBoundingClientRect` reports it: the document position minus the
    /// scroll offsets of the boxes it scrolls with. A box positioned against
    /// the viewport (fixed, contained by the root box) ignores the viewport
    /// scroll.
    pub fn dom_node_client_rect(&self, node: &NodePtr) -> Option<LayoutMetrics> {
        let node_id = self.blitz_node_id_for_dom(node)?;
        let size = self.inner.get_node(node_id)?.final_layout().size;
        let (mut x, mut y) = (0.0_f32, 0.0_f32);
        let mut fixed_to_viewport = false;
        let mut current = Some(node_id);
        while let Some(id) = current {
            let Some(n) = self.inner.get_node(id) else {
                break;
            };
            x += n.final_layout().location.x;
            y += n.final_layout().location.y;
            if id != node_id {
                x -= n.scroll_offset().x as f32;
                y -= n.scroll_offset().y as f32;
            }
            let fixed = n.primary_styles().is_some_and(|style| {
                style.get_box().position == style::computed_values::position::T::Fixed
            });
            let contained_by_root = n.containing_block().is_none_or(|cb| n.with(cb).is_root_box());
            if fixed && contained_by_root {
                fixed_to_viewport = true;
            }
            current = n.containing_block();
        }
        if !fixed_to_viewport {
            let scroll = self.inner.viewport_scroll();
            x -= scroll.x as f32;
            y -= scroll.y as f32;
        }
        Some(LayoutMetrics {
            x,
            y,
            width: size.width,
            height: size.height,
        })
    }

    /// Border-box and content-box sizes of `node`, for ResizeObserver. The
    /// content box excludes padding, border and scrollbars.
    pub fn dom_node_box_sizes(&self, node: &NodePtr) -> Option<BoxSizes> {
        let node_id = self.blitz_node_id_for_dom(node)?;
        let layout = self.inner.get_node(node_id)?.final_layout();
        let (border, padding) = (layout.border, layout.padding);
        let width = layout.size.width;
        let height = layout.size.height;
        let content_width = width - border.left - border.right - padding.left - padding.right
            - layout.scrollbar_size.width;
        let content_height = height - border.top - border.bottom - padding.top - padding.bottom
            - layout.scrollbar_size.height;
        Some(BoxSizes {
            border_box: (width, height),
            content_box: (content_width.max(0.0), content_height.max(0.0)),
            padding_offset: (padding.left, padding.top),
        })
    }

    fn collect_by_tag_from_blitz(
        &self,
        node_id: NodeId,
        tag: &str,
        start: &NodePtr,
        out: &mut Vec<NodePtr>,
    ) {
        let Some(node) = self.inner.get_node(node_id) else {
            return;
        };
        if let Some(element) = node.data.downcast_element()
            && (tag == "*" || (*element.name.local).eq_ignore_ascii_case(tag))
                && let Some(dom_node) = self.dom_node_for_blitz_id(node_id)
                && is_element_node(&dom_node)
                && query_can_see(start, &dom_node)
            {
                out.push(dom_node);
            }
        for child_id in node.children.iter().copied() {
            self.collect_by_tag_from_blitz(child_id, tag, start, out);
        }
    }

    #[allow(dead_code)]
    pub fn sync_append_child(&mut self, parent: &NodePtr, child: &NodePtr) -> bool {
        let op = MirrorOp {
            op_name: "sync_append_child",
            legacy_node: Some(legacy_node_key(child)),
            parent: Some(legacy_node_key(parent)),
            child: Some(legacy_node_key(child)),
            shadow_root: is_shadow_root_node(child),
        };
        let Some(parent_id) = self.blitz_node_id_for_dom(parent) else {
            self.record_mirror_failure(
                &MirrorOp {
                    legacy_node: Some(legacy_node_key(parent)),
                    ..op
                },
                MirrorMutationFailure::MissingMapping,
            );
            return false;
        };
        let parent_ns = self.node_namespace(parent_id).unwrap_or(ns!(html));
        let updated = catch_stylo_panic("appending DOM mutation into Blitz document", || {
            let child_ids = {
                let mut maps = BlitzNodeMaps {
                    legacy_to_blitz: &mut self.legacy_to_blitz,
                    blitz_to_legacy: &mut self.blitz_to_legacy,
                };
                let mut mutator = self.inner.mutate();
                blitz_ids_for_dom_child(&mut mutator, child, &parent_ns, &mut maps)
            };
            if child_ids.is_empty() {
                return false;
            }
            let mut mutator = self.inner.mutate();
            mutator.append_children(parent_id, &child_ids);
            true
        })
        .unwrap_or(false);
        let child_id = self.blitz_node_id_for_dom(child);
        self.finish_mirror_mutation(&op, child_id, updated);
        updated
    }

    pub fn sync_insert_before(
        &mut self,
        parent: &NodePtr,
        new_child: &NodePtr,
        ref_child: Option<&NodePtr>,
    ) -> bool {
        let op = MirrorOp {
            op_name: "sync_insert_before",
            legacy_node: Some(legacy_node_key(new_child)),
            parent: Some(legacy_node_key(parent)),
            child: Some(legacy_node_key(new_child)),
            shadow_root: is_shadow_root_node(new_child),
        };
        let Some(parent_id) = self.blitz_node_id_for_dom(parent) else {
            self.record_mirror_failure(
                &MirrorOp {
                    legacy_node: Some(legacy_node_key(parent)),
                    ..op
                },
                MirrorMutationFailure::MissingMapping,
            );
            return false;
        };
        let parent_ns = self.node_namespace(parent_id).unwrap_or(ns!(html));
        let anchor_id = ref_child.and_then(|node| self.blitz_node_id_for_dom(node));
        let updated = catch_stylo_panic("inserting DOM mutation into Blitz document", || {
            let child_ids = {
                let mut maps = BlitzNodeMaps {
                    legacy_to_blitz: &mut self.legacy_to_blitz,
                    blitz_to_legacy: &mut self.blitz_to_legacy,
                };
                let mut mutator = self.inner.mutate();
                blitz_ids_for_dom_child(&mut mutator, new_child, &parent_ns, &mut maps)
            };
            if child_ids.is_empty() {
                return false;
            }
            let mut mutator = self.inner.mutate();
            if let Some(anchor_id) = anchor_id {
                mutator.insert_nodes_before(anchor_id, &child_ids);
            } else {
                mutator.append_children(parent_id, &child_ids);
            }
            true
        })
        .unwrap_or(false);
        let child_id = self.blitz_node_id_for_dom(new_child);
        self.finish_mirror_mutation(&op, child_id, updated);
        updated
    }

    pub fn sync_remove_child(&mut self, child: &NodePtr) -> bool {
        let op = MirrorOp {
            op_name: "sync_remove_child",
            legacy_node: Some(legacy_node_key(child)),
            parent: crate::dom::parent_ptr(child).map(|parent| legacy_node_key(&parent)),
            child: Some(legacy_node_key(child)),
            shadow_root: is_shadow_root_node(child),
        };
        let Some(child_id) = self.blitz_node_id_for_dom(child) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let updated = catch_stylo_panic("removing DOM mutation from Blitz document", || {
            let mut mutator = self.inner.mutate();
            mutator.remove_node(child_id);
            true
        })
        .unwrap_or(false);
        if updated {
            remove_subtree_mapping(child, &mut self.legacy_to_blitz, &mut self.blitz_to_legacy);
        }
        self.finish_mirror_mutation(&op, Some(child_id), updated);
        updated
    }

    #[allow(dead_code)]
    pub fn sync_replace_child(
        &mut self,
        parent: &NodePtr,
        new_child: &NodePtr,
        old_child: &NodePtr,
    ) -> bool {
        let op = MirrorOp {
            op_name: "sync_replace_child",
            legacy_node: Some(legacy_node_key(new_child)),
            parent: Some(legacy_node_key(parent)),
            child: Some(legacy_node_key(new_child)),
            shadow_root: is_shadow_root_node(new_child) || is_shadow_root_node(old_child),
        };
        let Some(old_id) = self.blitz_node_id_for_dom(old_child) else {
            self.record_mirror_failure(
                &MirrorOp {
                    legacy_node: Some(legacy_node_key(old_child)),
                    ..op
                },
                MirrorMutationFailure::MissingMapping,
            );
            return false;
        };
        let parent_ns = self
            .blitz_node_id_for_dom(parent)
            .and_then(|id| self.node_namespace(id))
            .unwrap_or(ns!(html));
        let updated = catch_stylo_panic("replacing DOM mutation in Blitz document", || {
            let child_ids = {
                let mut maps = BlitzNodeMaps {
                    legacy_to_blitz: &mut self.legacy_to_blitz,
                    blitz_to_legacy: &mut self.blitz_to_legacy,
                };
                let mut mutator = self.inner.mutate();
                blitz_ids_for_dom_child(&mut mutator, new_child, &parent_ns, &mut maps)
            };
            if child_ids.is_empty() {
                return false;
            }
            let mut mutator = self.inner.mutate();
            mutator.replace_node_with(old_id, &child_ids);
            true
        })
        .unwrap_or(false);
        if updated {
            remove_subtree_mapping(
                old_child,
                &mut self.legacy_to_blitz,
                &mut self.blitz_to_legacy,
            );
        }
        let new_id = self.blitz_node_id_for_dom(new_child);
        self.finish_mirror_mutation(&op, new_id.or(Some(old_id)), updated);
        updated
    }

    pub fn sync_set_attribute(&mut self, node: &NodePtr, name: &str, value: &str) -> bool {
        let op = MirrorOp::for_node("sync_set_attribute", node);
        let Some(node_id) = self.blitz_node_id_for_dom(node) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let updated = catch_stylo_panic("setting DOM attribute in Blitz document", || {
            let mut mutator = self.inner.mutate();
            mutator.set_attribute(node_id, attr_qual_name_from_str(name), value);
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(node_id), updated);
        updated
    }

    /// Shows `value` in a text input's rendering without touching the DOM's
    /// `value` attribute (an input's current value is separate from it). Blitz
    /// refreshes a text input's editor text whenever its `value` attribute is
    /// set, so this writes only the render tree's copy.
    pub fn show_text_input_value(&mut self, node: &NodePtr, value: &str) -> bool {
        self.sync_set_attribute(node, "value", value)
    }

    /// Reflects `checked` in a checkbox/radio input's rendering without
    /// modifying the legacy DOM's `checked` content attribute.
    pub fn show_checkbox_checked(&mut self, node: &NodePtr, checked: bool) -> bool {
        if checked {
            self.sync_set_attribute(node, "checked", "true")
        } else {
            self.sync_remove_attribute(node, "checked")
        }
    }

    pub fn sync_remove_attribute(&mut self, node: &NodePtr, name: &str) -> bool {
        let op = MirrorOp::for_node("sync_remove_attribute", node);
        let Some(node_id) = self.blitz_node_id_for_dom(node) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let updated = catch_stylo_panic("removing DOM attribute from Blitz document", || {
            let mut mutator = self.inner.mutate();
            mutator.clear_attribute(node_id, attr_qual_name_from_str(name));
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(node_id), updated);
        updated
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn sync_all_attributes(&mut self, node: &NodePtr) -> bool {
        let op = MirrorOp::for_node("sync_all_attributes", node);
        let Some(node_id) = self.blitz_node_id_for_dom(node) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let Ok(node_borrow) = node.try_borrow() else {
            self.record_mirror_mutation(
                &op,
                Some(node_id),
                MirrorMutationResult::Failed,
                Some(MirrorMutationFailure::SyncOperationFailed),
            );
            return false;
        };
        let attrs = match &*node_borrow {
            Node::Element(el) => el
                .attributes
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        drop(node_borrow);
        let updated = catch_stylo_panic("replacing DOM attributes in Blitz document", || {
            // Diff existing Blitz attributes against the desired DOM attributes
            // and apply only real changes. A blanket clear-all-then-set-all
            // churns every attribute; in particular clearing `href` on a
            // `<link>` whose stylesheet has not finished its async load makes
            // blitz-dom panic in `unload_stylesheet` (`unreachable!()` at
            // mutator.rs), which we catch but only by forcing a full snapshot
            // rebuild. Polymer re-stamps already-present attributes constantly,
            // so diffing keeps those as in-place value updates (set_attribute)
            // instead of a remove+add that trips the stylesheet-unload path.
            let existing: Vec<(QualName, String)> = self
                .inner
                .get_node(node_id)
                .and_then(|node| node.data.downcast_element())
                .map(|element| {
                    element
                        .attrs
                        .iter()
                        .map(|attr| (attr.name.clone(), attr.value.clone()))
                        .collect()
                })
                .unwrap_or_default();
            let desired: Vec<(QualName, String)> = attrs
                .iter()
                .map(|(name, value)| (attr_qual_name_from_str(name), value.clone()))
                .collect();

            let mut mutator = self.inner.mutate();
            // Remove attributes that are no longer present in the DOM.
            for (name, _) in &existing {
                if !desired.iter().any(|(dname, _)| dname == name) {
                    mutator.clear_attribute(node_id, name.clone());
                }
            }
            // Add new attributes and update those whose value changed.
            for (name, value) in &desired {
                let unchanged = existing
                    .iter()
                    .any(|(ename, evalue)| ename == name && evalue == value);
                if !unchanged {
                    mutator.set_attribute(node_id, name.clone(), value);
                }
            }
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(node_id), updated);
        updated
    }

    pub fn sync_text_node(&mut self, node: &NodePtr, text: &str) -> bool {
        let op = MirrorOp::for_node("sync_text_node", node);
        let Some(node_id) = self.blitz_node_id_for_dom(node) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let updated = catch_stylo_panic("setting DOM text in Blitz document", || {
            let mut mutator = self.inner.mutate();
            mutator.set_node_text(node_id, text);
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(node_id), updated);
        updated
    }

    pub fn sync_attach_shadow_root(
        &mut self,
        host: &NodePtr,
        shadow_root: &NodePtr,
        mode: &str,
    ) -> bool {
        let op = MirrorOp {
            op_name: "sync_attach_shadow_root",
            legacy_node: Some(legacy_node_key(shadow_root)),
            parent: Some(legacy_node_key(host)),
            child: Some(legacy_node_key(shadow_root)),
            shadow_root: true,
        };
        let Some(host_id) = self.blitz_node_id_for_dom(host) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let host_ns = self.node_namespace(host_id).unwrap_or(ns!(html));
        let updated = catch_stylo_panic("attaching ShadowRoot in Blitz document", || {
            // Attaching a shadow root changes the host's *entire composed child
            // list*: light children that were previously rendered are replaced
            // by the synthetic shadow container. Appending the container while
            // retaining those old Blitz children leaves the two trees divergent.
            let existing_child_ids = self
                .inner
                .get_node(host_id)
                .map(|node| node.children.clone())
                .unwrap_or_default();
            for child_id in existing_child_ids {
                remove_blitz_subtree_mapping(
                    child_id,
                    &mut self.legacy_to_blitz,
                    &mut self.blitz_to_legacy,
                );
            }
            {
                let mut mutator = self.inner.mutate();
                mutator.remove_and_drop_all_children(host_id);
            }

            let child_ids = {
                let mut maps = BlitzNodeMaps {
                    legacy_to_blitz: &mut self.legacy_to_blitz,
                    blitz_to_legacy: &mut self.blitz_to_legacy,
                };
                let mut mutator = self.inner.mutate();
                let mut ids = Vec::new();
                for child in child_nodes_for_blitz(host) {
                    if Rc::ptr_eq(&child, shadow_root) {
                        ids.push(create_shadow_root_node(
                            &mut mutator,
                            &child,
                            &host_ns,
                            mode,
                            &mut maps,
                        ));
                    } else {
                        ids.extend(blitz_ids_for_dom_child(
                            &mut mutator,
                            &child,
                            &host_ns,
                            &mut maps,
                        ));
                    }
                }
                ids
            };
            if !child_ids.is_empty() {
                let mut mutator = self.inner.mutate();
                mutator.append_children(host_id, &child_ids);
            }
            true
        })
        .unwrap_or(false);
        let shadow_id = self.blitz_node_id_for_dom(shadow_root);
        self.finish_mirror_mutation(&op, shadow_id, updated);
        updated
    }

    pub fn sync_replace_children(&mut self, parent: &NodePtr) -> bool {
        let op = MirrorOp::for_parent("sync_replace_children", parent);
        let Some(parent_id) = self.blitz_node_id_for_dom(parent) else {
            self.record_mirror_failure(&op, MirrorMutationFailure::MissingMapping);
            return false;
        };
        let parent_ns = self.node_namespace(parent_id).unwrap_or(ns!(html));
        let updated = catch_stylo_panic("replacing DOM children in Blitz document", || {
            let existing_child_ids = self
                .inner
                .get_node(parent_id)
                .map(|node| node.children.clone())
                .unwrap_or_default();
            for child_id in existing_child_ids {
                remove_blitz_subtree_mapping(
                    child_id,
                    &mut self.legacy_to_blitz,
                    &mut self.blitz_to_legacy,
                );
            }
            {
                let mut mutator = self.inner.mutate();
                mutator.remove_and_drop_all_children(parent_id);
            }

            let child_ids = {
                let mut maps = BlitzNodeMaps {
                    legacy_to_blitz: &mut self.legacy_to_blitz,
                    blitz_to_legacy: &mut self.blitz_to_legacy,
                };
                let mut mutator = self.inner.mutate();
                let mut ids = Vec::new();
                for child in child_nodes_for_blitz(parent) {
                    ids.extend(blitz_ids_for_dom_child(
                        &mut mutator,
                        &child,
                        &parent_ns,
                        &mut maps,
                    ));
                }
                ids
            };
            if !child_ids.is_empty() {
                let mut mutator = self.inner.mutate();
                mutator.append_children(parent_id, &child_ids);
            }
            true
        })
        .unwrap_or(false);
        self.finish_mirror_mutation(&op, Some(parent_id), updated);
        updated
    }

    fn node_namespace(&self, node_id: NodeId) -> Option<markup5ever::Namespace> {
        self.inner
            .get_node(node_id)
            .and_then(|node| node.data.downcast_element())
            .map(|element| element.name.ns.clone())
    }

    /// Scrolls the viewport to `y` CSS pixels. Painting offsets content by it
    /// and culls against the scrolled viewport; layout metrics and hit tests
    /// stay in document coordinates.
    pub fn set_scroll_y(&mut self, y: f64) {
        self.inner
            .set_viewport_scroll(blitz_dom::Point { x: 0.0, y });
    }

    /// Updates Blitz hover (`:hover`) state at document coordinates `(x, y)`.
    /// Returns whether hover state or overlay scrollbars changed.
    pub fn set_hover_to(&mut self, x: f32, y: f32) -> bool {
        let changed = self.inner.set_hover_to(x, y);
        if changed {
            self.needs_resolve = true;
        }
        changed
    }

    /// Clears Blitz hover state when the pointer leaves the page viewport.
    pub fn clear_hover(&mut self) -> bool {
        let changed = self.inner.clear_hover();
        if changed {
            self.needs_resolve = true;
        }
        changed
    }

    /// Marks the currently hovered node as `:active` on pointer press.
    pub fn activate_hover_node(&mut self) -> bool {
        let changed = self.inner.active_node();
        if changed {
            self.needs_resolve = true;
        }
        changed
    }

    /// Clears the `:active` state on pointer release.
    pub fn unactivate_hover_node(&mut self) -> bool {
        let changed = self.inner.unactive_node();
        if changed {
            self.needs_resolve = true;
        }
        changed
    }

    /// Returns the cursor icon for the currently hovered layout node, if known.
    pub fn cursor_icon(&self) -> Option<winit::window::CursorIcon> {
        self.inner.get_cursor()
    }

    /// Syncs DOM focus (`:focus` / `:focus-visible`) to Blitz for `node`, or clears it.
    pub fn set_focus_node(&mut self, node: Option<&NodePtr>) -> bool {
        let changed = match node {
            Some(node) => self
                .blitz_node_id_for_dom(node)
                .is_some_and(|id| self.inner.set_focus_to(id)),
            None => {
                let had_focus = self.inner.get_focussed_node_id().is_some();
                self.inner.clear_focus();
                had_focus
            }
        };
        if changed {
            self.needs_resolve = true;
        }
        changed
    }

    /// Uploads a decoded RGBA8 raster frame (e.g. from a `<video>` element) directly
    /// into the Blitz element's `SpecialElementData::Image` so `blitz-paint` composites
    /// it in exact CSS stacking order with `object-fit` and border-radius clipping.
    ///
    /// Returns `true` when the node exists and was updated. Only marks layout dirty
    /// when the intrinsic `(width, height)` changed (e.g. first frame or quality switch),
    /// keeping steady-state 30/60fps playback free of DOM/style reflows.
    pub fn set_element_raster_frame(
        &mut self,
        node: &NodePtr,
        width: u32,
        height: u32,
        data: peniko::Blob<u8>,
    ) -> bool {
        let Some(blitz_id) = self.blitz_node_id_for_dom(node) else {
            return false;
        };
        let Some(blitz_node) = self.inner.get_node_mut(blitz_id) else {
            return false;
        };
        let Some(element) = blitz_node.element_data_mut() else {
            return false;
        };
        let same_dims = element
            .raster_image_data()
            .is_some_and(|img| img.width == width && img.height == height);
        element.special_data = blitz_dom::node::SpecialElementData::Image(Box::new(
            blitz_dom::node::ImageData::Raster(blitz_dom::node::RasterImageData {
                width,
                height,
                data,
            }),
        ));
        if !same_dims {
            self.needs_resolve = true;
        }
        true
    }

    /// Queue a decoded video frame (planar YUV420P or RGBA8) for GPU upload on
    /// `node`. Keeps the same `peniko::Blob::id()` across steady-state frames
    /// at the same `(width, height)` so Blitz layout and `paint_to_scene` are
    /// completely skipped during steady-state playback.
    pub(crate) fn queue_video_frame(&mut self, node: &NodePtr, frame: DecodedVideoFrame) -> bool {
        let Some(blitz_id) = self.blitz_node_id_for_dom(node) else {
            return false;
        };
        let w = frame.width;
        let h = frame.height;
        if w == 0 || h == 0 {
            return false;
        }
        let has_current_handle = self
            .video_image_handles
            .get(&blitz_id)
            .is_some_and(|(hw, hh, _)| *hw == w && *hh == h)
            && self.element_has_raster_frame(node);

        let image_handle = if has_current_handle {
            self.video_image_handles[&blitz_id].2.clone()
        } else {
            // Empty placeholder blob whose unique `Blob::id()` is overridden in
            // Vello with the GPU-converted `Rgba8Unorm` texture.
            let placeholder = peniko::Blob::new(Arc::new(&[] as &'static [u8]));
            let handle = peniko::ImageData {
                data: placeholder.clone(),
                format: peniko::ImageFormat::Rgba8,
                alpha_type: peniko::ImageAlphaType::Alpha,
                width: w,
                height: h,
            };
            if !self.set_element_raster_frame(node, w, h, placeholder) {
                return false;
            }
            // Force a fresh `paint_to_scene` so the scene picks up the new `Blob::id()`.
            self.needs_resolve = true;
            self.video_image_handles.insert(blitz_id, (w, h, handle.clone()));
            handle
        };

        self.latest_video_frames.insert(blitz_id, frame.clone());
        self.pending_gpu_video_frames.insert(
            blitz_id,
            PendingGpuVideoFrame {
                image_handle,
                frame,
            },
        );
        true
    }

    /// Drain queued video frames to upload to GPU textures before Vello renders.
    pub(crate) fn take_pending_gpu_video_frames(&mut self) -> Vec<PendingGpuVideoFrame> {
        self.pending_gpu_video_frames
            .drain()
            .map(|(_, v)| v)
            .collect()
    }

    /// Active video `Blob::id()` handles currently referenced by this document.
    pub(crate) fn active_video_blob_ids(&self) -> HashSet<u64> {
        self.video_image_handles
            .values()
            .map(|(_, _, img)| img.data.id())
            .collect()
    }

    /// Convert any queued planar YUV420P video frames to CPU RGBA8 for the
    /// headless screenshot renderer (`VelloImageRenderer`), which does not
    /// expose `Renderer::override_image`.
    pub(crate) fn materialize_video_frames_to_cpu_rgba(&mut self) {
        if self.latest_video_frames.is_empty() {
            return;
        }
        let entries: Vec<(NodeId, DecodedVideoFrame)> = self
            .latest_video_frames
            .iter()
            .map(|(&id, f)| (id, f.clone()))
            .collect();
        for (blitz_id, frame) in entries {
            let rgba = frame.to_rgba8_blob();
            if let Some(blitz_node) = self.inner.get_node_mut(blitz_id)
                && let Some(element) = blitz_node.element_data_mut()
            {
                element.special_data = blitz_dom::node::SpecialElementData::Image(Box::new(
                    blitz_dom::node::ImageData::Raster(blitz_dom::node::RasterImageData {
                        width: frame.width,
                        height: frame.height,
                        data: rgba,
                    }),
                ));
            }
        }
        self.pending_gpu_video_frames.clear();
    }

    /// True if style, layout, or network resources changed since the last paint.
    pub(crate) fn needs_repaint(&self) -> bool {
        self.needs_resolve || self.has_delivered_resources()
    }

    /// Returns `true` when the Blitz node for `node` currently holds a raster image frame.
    pub fn element_has_raster_frame(&self, node: &NodePtr) -> bool {
        let Some(blitz_id) = self.blitz_node_id_for_dom(node) else {
            return false;
        };
        self.inner
            .get_node(blitz_id)
            .and_then(|n| n.element_data())
            .and_then(|e| e.raster_image_data())
            .is_some()
    }

    pub fn paint_to_scene(&mut self, scene: &mut Scene, width: u32, height: u32) -> PaintResult {
        if !self.ensure_resolved() {
            return self.paint_failure_result("resolving before paint");
        }
        let mut painter = VelloScenePainter::new(scene);
        let painted = catch_stylo_panic("painting Blitz document", || {
            blitz_paint::paint_scene(&mut painter, &mut self.inner, 1.0, width, height, 0, 0);
        })
        .is_some();
        self.finish_paint_attempt("paint_to_scene", painted)
    }

    pub fn paint_with(
        &mut self,
        painter: &mut impl PaintScene,
        width: u32,
        height: u32,
    ) -> PaintResult {
        if !self.ensure_resolved() {
            return self.paint_failure_result("resolving before paint_with");
        }
        let painted = catch_stylo_panic("painting Blitz document", || {
            blitz_paint::paint_scene(painter, &mut self.inner, 1.0, width, height, 0, 0);
        })
        .is_some();
        self.finish_paint_attempt("paint_with", painted)
    }

    fn finish_paint_attempt(&mut self, context: &'static str, painted: bool) -> PaintResult {
        if painted {
            let previous_failures = self.consecutive_panics;
            self.healthy = true;
            self.consecutive_panics = 0;
            if previous_failures > 0 {
                log::info!(
                    "Blitz paint recovered in {context} after {previous_failures} consecutive failures"
                );
            }
            PaintResult::PaintedCurrentFrame
        } else {
            self.consecutive_panics += 1;
            if self.consecutive_panics >= MAX_CONSECUTIVE_PANICS {
                self.healthy = false;
            }
            self.paint_failure_result(context)
        }
    }

    fn paint_failure_result(&self, context: &'static str) -> PaintResult {
        if self.healthy {
            log::warn!(
                "Recoverable Blitz paint failure in {context}; consecutive_failures={}",
                self.consecutive_panics
            );
            PaintResult::FailedRecoverable
        } else {
            log::error!(
                "Unhealthy Blitz paint failure in {context}; consecutive_failures={}",
                self.consecutive_panics
            );
            PaintResult::FailedUnhealthy
        }
    }

    /// TEMP: walk the tree printing each element's tag, computed size, position
    /// and display, to find where YouTube's height collapses to ~0.
    pub fn debug_layout_sizes(&self) -> String {
        let mut out = String::new();
        self.dump_node(self.inner.root_element().id, 0, &mut out);
        out
    }

    fn dump_node(&self, node_id: NodeId, depth: usize, out: &mut String) {
        if depth > 18 {
            return;
        }
        let Some(node) = self.inner.get_node(node_id) else {
            return;
        };
        if let Some(el) = node.data.downcast_element() {
            let s = node.final_layout().size;
            let loc = node.final_layout().location;
            let disp = node
                .primary_styles()
                .map(|st| format!("{:?}", st.clone_display()))
                .unwrap_or_else(|| "?".into());
            // Only print element rows that are interesting (skip deep tiny text wrappers).
            out.push_str(&format!(
                "\n{:indent$}{} {}x{} @({:.0},{:.0}) {}",
                "",
                el.name.local,
                s.width as i32,
                s.height as i32,
                loc.x,
                loc.y,
                disp,
                indent = depth * 2
            ));
            // Stop descending once we are clearly inside a collapsed subtree but
            // still show the first couple of children for context.
            let limit = if depth < 6 { 400 } else { 3 };
            for &cid in node.children.iter().take(limit) {
                self.dump_node(cid, depth + 1, out);
            }
        }
    }

    pub fn debug_summary(&self) -> String {
        let root = self.inner.root_element();
        let mut counts = NodeCounts::default();
        collect_node_counts(root, &mut counts);

        let mut top_tags = Vec::new();
        for &child_id in root.children.iter().take(8) {
            if let Some(node) = self.inner.get_node(child_id) {
                if let Some(el) = node.data.downcast_element() {
                    top_tags.push(el.name.local.to_string());
                } else if matches!(node.data, blitz_dom::NodeData::Text(_)) {
                    top_tags.push("#text".to_string());
                }
            }
        }

        format!(
            "root={} nodes={} elements={} text={} top=[{}] text_len={}",
            root.data
                .downcast_element()
                .map(|el| el.name.local.to_string())
                .unwrap_or_else(|| "#document".to_string()),
            counts.total,
            counts.elements,
            counts.text,
            top_tags.join(","),
            root.text_content().len()
        )
    }

    fn resolve_inner(&mut self) -> bool {
        // Once the Stylo circuit breaker has tripped, stop re-attempting the
        // resolve. The panic it guards against is an upstream Stylo bug
        // (servo/stylo#387, fixed on `main` but unreleased): an element reaches
        // style invalidation with `ElementStyles` allocated but no primary
        // computed style, and `ElementStyles::primary()` unwraps `None`. The
        // tree state is persistent, so every retry re-panics, and in the
        // windowed app each resize/redraw drives another resolve that would
        // otherwise spin on the panic forever. Skipping keeps the last
        // successfully resolved styles and layout (the last good frame).
        if !self.healthy {
            return false;
        }
        // Clear before resolving so deliveries arriving mid-resolve stay marked.
        self.net_state.delivered.store(false, Ordering::Release);
        let resolved = {
            let _traversal = STYLO_TRAVERSAL_LOCK
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            catch_stylo_panic("resolving Blitz document", || {
                self.inner.resolve(0.0);
            })
            .is_some()
        };
        if resolved {
            self.layout_generation += 1;
            self.needs_resolve = false;
            self.healthy = true;
            self.consecutive_panics = 0;
        } else {
            self.consecutive_panics += 1;
            if self.consecutive_panics >= MAX_CONSECUTIVE_PANICS {
                self.healthy = false;
            }
        }
        resolved
    }
}

fn next_snapshot_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl crate::dom::change::RenderSink for BlitzDocument {
    fn apply_change(
        &mut self,
        change: &crate::dom::change::DomChange,
    ) -> Result<(), crate::dom::change::MirrorError> {
        use crate::dom::change::{DomChange, MirrorError};
        let ok = match change {
            DomChange::ChildInserted {
                parent,
                child,
                reference_child: Some(reference),
                ..
            } => self.sync_insert_before(parent, child, Some(reference)),
            DomChange::ChildInserted {
                parent,
                child,
                reference_child: None,
                ..
            } => self.sync_append_child(parent, child),
            DomChange::ChildRemoved { child, .. } => self.sync_remove_child(child),
            DomChange::ChildrenReplaced { parent, .. } => self.sync_replace_children(parent),
            DomChange::AttributeSet {
                node,
                name,
                new_value,
                ..
            } => self.sync_set_attribute(node, name, new_value),
            DomChange::AttributeRemoved { node, name, .. } => {
                self.sync_remove_attribute(node, name)
            }
            DomChange::TextChanged {
                node, new_value, ..
            } => self.sync_text_node(node, new_value),
        };
        if ok {
            Ok(())
        } else {
            Err(MirrorError::SyncFailed)
        }
    }
}

fn append_dom_children(
    mutator: &mut DocumentMutator<'_>,
    parent_id: NodeId,
    node: &NodePtr,
    parent_ns: &markup5ever::Namespace,
    maps: &mut BlitzNodeMaps<'_>,
) {
    for child in child_nodes_for_blitz(node) {
        let child_id = create_dom_node(mutator, &child, parent_ns, maps);
        mutator.append_children(parent_id, &[child_id]);
    }
}

struct BlitzNodeMaps<'a> {
    legacy_to_blitz: &'a mut BTreeMap<usize, NodeId>,
    blitz_to_legacy: &'a mut BTreeMap<NodeId, NodePtr>,
}

fn create_dom_node(
    mutator: &mut DocumentMutator<'_>,
    node: &NodePtr,
    parent_ns: &markup5ever::Namespace,
    maps: &mut BlitzNodeMaps<'_>,
) -> NodeId {
    if let Some(&existing) = maps.legacy_to_blitz.get(&legacy_node_key(node)) {
        return existing;
    }

    if is_shadow_root_node(node) {
        return create_shadow_root_node(mutator, node, parent_ns, "open", maps);
    }

    match &*node.borrow() {
        Node::Text(text) => {
            let id = mutator.create_text_node(&text.content);
            maps.legacy_to_blitz.insert(legacy_node_key(node), id);
            maps.blitz_to_legacy.insert(id, node.clone());
            id
        }
        // Comments mirror 1:1 as Blitz comment nodes (Blitz's layout generates
        // no boxes for them), keeping child indices and insert-before anchors
        // aligned between the legacy DOM and the mirror.
        Node::Comment(comment) => {
            let id = mutator.create_comment_node(&comment.content);
            maps.legacy_to_blitz.insert(legacy_node_key(node), id);
            maps.blitz_to_legacy.insert(id, node.clone());
            id
        }
        Node::Document { .. } => {
            let fragment_id =
                mutator.create_element(element_qual_name_from_str("div", parent_ns), Vec::new());
            maps.legacy_to_blitz
                .insert(legacy_node_key(node), fragment_id);
            maps.blitz_to_legacy.insert(fragment_id, node.clone());
            append_dom_children(mutator, fragment_id, node, parent_ns, maps);
            fragment_id
        }
        Node::Element(el) => {
            let name = element_qual_name_from_str(&el.tag_name, parent_ns);
            let child_ns = namespace_for_children(&el.tag_name, &name.ns);
            let attrs = el
                .attributes
                .iter()
                .map(|(name, value)| Attribute {
                    name: attr_qual_name_from_str(name),
                    value: value.clone(),
                })
                .collect();
            let id = mutator.create_element(name, attrs);
            maps.legacy_to_blitz.insert(legacy_node_key(node), id);
            maps.blitz_to_legacy.insert(id, node.clone());
            append_dom_children(mutator, id, node, &child_ns, maps);
            id
        }
    }
}

fn create_shadow_root_node(
    mutator: &mut DocumentMutator<'_>,
    shadow_root: &NodePtr,
    parent_ns: &markup5ever::Namespace,
    mode: &str,
    maps: &mut BlitzNodeMaps<'_>,
) -> NodeId {
    if let Some(&existing) = maps.legacy_to_blitz.get(&legacy_node_key(shadow_root)) {
        return existing;
    }
    let host_tag = crate::dom::parent_ptr(shadow_root)
        .and_then(|host| {
            host.try_borrow().ok().and_then(|node| match &*node {
                Node::Element(el) => Some(el.tag_name.clone()),
                _ => None,
            })
        })
        .unwrap_or_default();
    let attrs = vec![
        Attribute {
            name: attr_qual_name_from_str("style"),
            value: "display: contents".to_string(),
        },
        Attribute {
            name: attr_qual_name_from_str("data-aurora-shadow-root"),
            value: "true".to_string(),
        },
        Attribute {
            name: attr_qual_name_from_str("data-aurora-shadow-mode"),
            value: mode.to_string(),
        },
        Attribute {
            name: attr_qual_name_from_str("data-aurora-shadow-host"),
            value: host_tag,
        },
    ];
    let id = mutator.create_element(element_qual_name_from_str("div", parent_ns), attrs);
    maps.legacy_to_blitz
        .insert(legacy_node_key(shadow_root), id);
    maps.blitz_to_legacy.insert(id, shadow_root.clone());
    append_dom_children(mutator, id, shadow_root, parent_ns, maps);
    id
}

fn blitz_ids_for_dom_child(
    mutator: &mut DocumentMutator<'_>,
    child: &NodePtr,
    parent_ns: &markup5ever::Namespace,
    maps: &mut BlitzNodeMaps<'_>,
) -> Vec<NodeId> {
    if is_document_fragment(child) && !is_shadow_root_node(child) {
        child_nodes_for_blitz(child)
            .into_iter()
            .map(|child| create_dom_node(mutator, &child, parent_ns, maps))
            .collect()
    } else {
        vec![create_dom_node(mutator, child, parent_ns, maps)]
    }
}

fn child_nodes_for_blitz(node: &NodePtr) -> Vec<NodePtr> {
    let backend = crate::dom::SyntheticShadowTreeBackend;
    backend.distribute_slots(node);
    backend.composed_children(node)
}

fn is_element_node(node: &NodePtr) -> bool {
    matches!(&*node.borrow(), Node::Element(_))
}

fn is_shadow_root_node(node: &NodePtr) -> bool {
    crate::dom::SyntheticShadowTreeBackend.is_shadow_root(node)
}

fn nearest_shadow_root(node: &NodePtr) -> Option<NodePtr> {
    crate::dom::SyntheticShadowTreeBackend.nearest_shadow_root(node)
}

fn query_can_see(start: &NodePtr, found: &NodePtr) -> bool {
    match (nearest_shadow_root(start), nearest_shadow_root(found)) {
        (Some(start_root), Some(found_root)) => std::rc::Rc::ptr_eq(&start_root, &found_root),
        (None, None) => true,
        _ => false,
    }
}

#[cfg(any(test, debug_assertions))]
fn blitz_attrs_to_map(element: &blitz_dom::ElementData) -> BTreeMap<String, String> {
    element
        .attrs
        .iter()
        .map(|attr| (attr_qual_name_to_string(&attr.name), attr.value.clone()))
        .collect()
}

#[cfg(any(test, debug_assertions))]
fn attr_qual_name_to_string(name: &QualName) -> String {
    match name.prefix.as_ref() {
        Some(prefix) => format!("{}:{}", prefix, name.local),
        None => name.local.to_string(),
    }
}

fn remove_subtree_mapping(
    node: &NodePtr,
    legacy_to_blitz: &mut BTreeMap<usize, NodeId>,
    blitz_to_legacy: &mut BTreeMap<NodeId, NodePtr>,
) {
    if let Some(blitz_id) = legacy_to_blitz.remove(&legacy_node_key(node)) {
        blitz_to_legacy.remove(&blitz_id);
    }
    for child in child_nodes_for_blitz(node) {
        remove_subtree_mapping(&child, legacy_to_blitz, blitz_to_legacy);
    }
}

fn remove_blitz_subtree_mapping(
    node_id: NodeId,
    legacy_to_blitz: &mut BTreeMap<usize, NodeId>,
    blitz_to_legacy: &mut BTreeMap<NodeId, NodePtr>,
) {
    let Some(dom_node) = blitz_to_legacy.remove(&node_id) else {
        return;
    };
    legacy_to_blitz.remove(&legacy_node_key(&dom_node));
    for child in child_nodes_for_blitz(&dom_node) {
        if let Some(child_id) = legacy_to_blitz.get(&legacy_node_key(&child)).copied() {
            remove_blitz_subtree_mapping(child_id, legacy_to_blitz, blitz_to_legacy);
        }
    }
}

fn document_bottom(node: &blitz_dom::Node) -> f32 {
    let own_bottom = node.final_layout().location.y + node.final_layout().size.height;
    node.children
        .iter()
        .map(|&child_id| document_bottom(node.with(child_id)))
        .fold(own_bottom, f32::max)
}

fn legacy_node_key(node: &NodePtr) -> usize {
    std::rc::Rc::as_ptr(node) as usize
}

fn is_document_fragment(node: &NodePtr) -> bool {
    matches!(&*node.borrow(), Node::Element(el) if el.tag_name == "#document-fragment")
}

fn element_qual_name_from_str(name: &str, parent_ns: &markup5ever::Namespace) -> QualName {
    QualName {
        prefix: None,
        ns: namespace_for_element(name, parent_ns),
        local: LocalName::from(name),
    }
}

fn attr_qual_name_from_str(name: &str) -> QualName {
    if let Some(local) = name.strip_prefix("xlink:") {
        return QualName {
            prefix: Some(namespace_prefix!("xlink")),
            ns: ns!(xlink),
            local: LocalName::from(local),
        };
    }
    if let Some(local) = name.strip_prefix("xml:") {
        return QualName {
            prefix: Some(namespace_prefix!("xml")),
            ns: ns!(xml),
            local: LocalName::from(local),
        };
    }
    if let Some(local) = name.strip_prefix("xmlns:") {
        return QualName {
            prefix: Some(namespace_prefix!("xmlns")),
            ns: ns!(xmlns),
            local: LocalName::from(local),
        };
    }
    if name == "xmlns" {
        return QualName {
            prefix: None,
            ns: ns!(xmlns),
            local: LocalName::from("xmlns"),
        };
    }

    QualName {
        prefix: None,
        ns: ns!(),
        local: LocalName::from(name),
    }
}

fn namespace_for_element(name: &str, parent_ns: &markup5ever::Namespace) -> markup5ever::Namespace {
    let lower = name.to_ascii_lowercase();
    if lower == "svg" {
        ns!(svg)
    } else if lower == "math" {
        ns!(mathml)
    } else if *parent_ns == ns!(svg) {
        ns!(svg)
    } else if *parent_ns == ns!(mathml) {
        ns!(mathml)
    } else {
        ns!(html)
    }
}

fn namespace_for_children(
    name: &str,
    element_ns: &markup5ever::Namespace,
) -> markup5ever::Namespace {
    if *element_ns == ns!(svg) && name.eq_ignore_ascii_case("foreignObject") {
        ns!(html)
    } else {
        element_ns.clone()
    }
}

fn catch_stylo_panic<T>(context: &str, f: impl FnOnce() -> T) -> Option<T> {
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => Some(value),
        Err(payload) => {
            log::warn!(
                "Blitz/Stylo panicked while {context}: {}",
                panic_payload_message(payload.as_ref())
            );
            repair_leaked_style_thread_state();
            None
        }
    }
}

/// Repair Stylo's thread-local style state after a caught panic.
///
/// `blitz_dom::BaseDocument::resolve_stylist` brackets the style traversal with
/// `thread_state::enter(LAYOUT)` / `exit(LAYOUT)`. If the traversal panics, the
/// unwind skips `exit`, leaving the `LAYOUT` flag set on this thread. Every
/// later resolve then aborts at `thread_state::enter`'s
/// `debug_assert!(!current_state.intersects(LAYOUT))` — including the clean
/// snapshot rebuild that would otherwise paint, so the page is wedged forever.
///
/// The original trigger (stylo#387's `ElementStyles::primary` unwrap on a
/// content-bearing YouTube route) is now fixed at the source by Aurora's stylo
/// patch (`scripts/patches/stylo-0.22.0/`), so this no longer fires
/// on that path. It stays as a general safety net: any future Stylo panic that
/// we catch must not leave the thread-state wedged.
///
/// Clearing the leaked flags lets the next resolve start from a clean state.
/// This relies on Aurora's `style` dependency resolving to the exact same
/// compiled `stylo` crate as blitz-dom (pinned `=0.18.0`), so we touch the same
/// thread-local.
fn repair_leaked_style_thread_state() {
    use style::thread_state::{self, ThreadState};

    let leaked = thread_state::get() & ThreadState::LAYOUT;
    if !leaked.is_empty() {
        thread_state::exit(leaked);
    }
}

fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(message) = payload.downcast_ref::<&'static str>() {
        message
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.as_str()
    } else {
        "non-string panic payload"
    }
}

#[derive(Default)]
struct NodeCounts {
    total: usize,
    elements: usize,
    text: usize,
}

fn collect_node_counts(node: &blitz_dom::Node, counts: &mut NodeCounts) {
    counts.total += 1;
    match &node.data {
        blitz_dom::NodeData::Element(_) | blitz_dom::NodeData::AnonymousBlock(_) => {
            counts.elements += 1;
            for &child_id in node.children.iter() {
                collect_node_counts(node.with(child_id), counts);
            }
        }
        blitz_dom::NodeData::Text(_) => {
            counts.text += 1;
        }
        blitz_dom::NodeData::Document(..) | blitz_dom::NodeData::Comment { .. } => {
            for &child_id in node.children.iter() {
                collect_node_counts(node.with(child_id), counts);
            }
        }
    }
}

/// Rejects syntax that could escape an `@media <query> {}` wrapper before
/// handing the query to Stylo's media list parser.
fn has_disallowed_media_tokens(query: &str) -> bool {
    fn scan(parser: &mut cssparser::Parser<'_, '_>) -> bool {
        while let Ok(token) = parser.next() {
            match token {
                cssparser::Token::CurlyBracketBlock
                | cssparser::Token::CloseCurlyBracket
                | cssparser::Token::Semicolon
                | cssparser::Token::BadString(_)
                | cssparser::Token::BadUrl(_) => return true,
                cssparser::Token::ParenthesisBlock
                | cssparser::Token::SquareBracketBlock
                | cssparser::Token::Function(_) => {
                    let invalid = parser.parse_nested_block(|nested| Ok::<_, cssparser::ParseError<'_, ()>>(scan(nested)));
                    if invalid.unwrap_or(true) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }
    let mut input = cssparser::ParserInput::new(query);
    let mut parser = cssparser::Parser::new(&mut input);
    scan(&mut parser)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::{Node, set_parent};
    use crate::identity::{Capabilities, IdentityKind};

    fn test_identity() -> Identity {
        Identity::new(
            "did:aurora:test",
            "Aurora Test",
            IdentityKind::Agent,
            Capabilities::all(),
        )
    }

    fn attr(name: &str, value: &str) -> BTreeMap<String, String> {
        BTreeMap::from([(name.to_string(), value.to_string())])
    }

    #[cfg(debug_assertions)] // only used by debug-only mirror tests
    fn body_from_document(document: &NodePtr) -> NodePtr {
        let Node::Document { children, .. } = &*document.borrow() else {
            panic!("expected document node");
        };
        let html = children.first().expect("document should have html").clone();
        let Node::Element(html_el) = &*html.borrow() else {
            panic!("expected html element");
        };
        html_el
            .children
            .iter()
            .find(|child| matches!(&*child.borrow(), Node::Element(el) if el.tag_name == "body"))
            .expect("document should have body")
            .clone()
    }

    fn styled_div(style: &str) -> NodePtr {
        Node::element_with_attributes("div", attr("style", style), Vec::new())
    }

    fn document_with_body_children(children: Vec<NodePtr>) -> NodePtr {
        let document = Node::document(vec![Node::element(
            "html",
            vec![
                Node::element("head", Vec::new()),
                Node::element("body", children),
            ],
        )]);
        crate::dom::reparent_subtree(&document);
        document
    }

    #[cfg(debug_assertions)]
    #[test]
    fn debug_mirror_integrity_accepts_initial_dom_snapshot() {
        let document = document_with_body_children(vec![Node::element_with_attributes(
            "p",
            attr("data-role", "greeting"),
            vec![Node::text("hello")],
        )]);

        let blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
            .expect("Blitz document should build");

        blitz_doc.validate_mirror_integrity().unwrap();
    }

    #[test]
    fn catch_stylo_panic_repairs_leaked_layout_thread_state() {
        use style::thread_state::{self, ThreadState};


        // Model `resolve_stylist`: it enters the LAYOUT thread-state, then the
        // style traversal panics (stylo#387) before the matching `exit`.
        let result: Option<()> = catch_stylo_panic("test traversal", || {
            thread_state::enter(ThreadState::LAYOUT);
            panic!("simulated stylo#387 traversal panic");
        });
        assert!(result.is_none());

        // Without the repair the leaked LAYOUT flag would wedge every later
        // resolve at `thread_state::enter`'s re-entry assertion. Confirm it is
        // cleared and a fresh enter/exit cycle succeeds.
        assert!(!thread_state::get().intersects(ThreadState::LAYOUT));
        thread_state::enter(ThreadState::LAYOUT);
        thread_state::exit(ThreadState::LAYOUT);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn debug_mirror_integrity_accepts_synced_dom_mutations() {
        let text = Node::text("old");
        let item = Node::element_with_attributes("p", attr("id", "item"), vec![text.clone()]);
        let document = document_with_body_children(vec![item.clone()]);
        let body = body_from_document(&document);
        let mut blitz_doc =
            BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
                .expect("Blitz document should build");

        let appended = Node::element("span", vec![Node::text("new")]);
        if let Node::Element(body_el) = &mut *body.borrow_mut() {
            body_el.children.push(appended.clone());
        }
        set_parent(&appended, &body);
        assert!(blitz_doc.sync_append_child(&body, &appended));
        blitz_doc.validate_mirror_integrity().unwrap();

        if let Node::Element(item_el) = &mut *item.borrow_mut() {
            item_el
                .attributes
                .insert("data-state".to_string(), "ready".to_string());
        }
        assert!(blitz_doc.sync_set_attribute(&item, "data-state", "ready"));
        blitz_doc.validate_mirror_integrity().unwrap();

        if let Node::Text(text_node) = &mut *text.borrow_mut() {
            text_node.content = "updated".to_string();
        }
        assert!(blitz_doc.sync_text_node(&text, "updated"));
        blitz_doc.validate_mirror_integrity().unwrap();

        if let Node::Element(body_el) = &mut *body.borrow_mut() {
            body_el
                .children
                .retain(|child| !std::rc::Rc::ptr_eq(child, &appended));
        }
        crate::dom::clear_parent(&appended);
        assert!(blitz_doc.sync_remove_child(&appended));
        blitz_doc.validate_mirror_integrity().unwrap();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn sync_all_attributes_diffs_add_update_and_remove() {
        // Regression: `sync_all_attributes` used to clear every attribute and
        // re-add it. Clearing `href` on a `<link>` whose stylesheet had not
        // finished loading panicked inside blitz-dom (`unload_stylesheet`),
        // forcing a snapshot rebuild on every Polymer attribute re-stamp. The
        // diffing path must keep unchanged/updated attributes as in-place sets
        // and only clear attributes that the DOM actually dropped.
        let mut starting = BTreeMap::new();
        starting.insert("rel".to_string(), "stylesheet".to_string());
        starting.insert("href".to_string(), "/a.css".to_string());
        starting.insert("data-stale".to_string(), "1".to_string());
        let link = Node::element_with_attributes("link", starting, Vec::new());
        let document = document_with_body_children(vec![link.clone()]);
        // A real base URL lets the `<link href>` resolve; the fetch is async so
        // the stylesheet's `special_data` stays unloaded — exactly the window
        // where a blanket clear of `href` would panic in `unload_stylesheet`.
        let mut blitz_doc = BlitzDocument::try_from_dom(
            &document,
            Some("https://example.com/"),
            &test_identity(),
            800,
            600,
        )
        .expect("Blitz document should build");

        // Polymer-style re-stamp: keep `rel`, change `href`, drop `data-stale`,
        // add `data-fresh`.
        if let Node::Element(link_el) = &mut *link.borrow_mut() {
            link_el.attributes.remove("data-stale");
            link_el
                .attributes
                .insert("href".to_string(), "/b.css".to_string());
            link_el
                .attributes
                .insert("data-fresh".to_string(), "1".to_string());
        }
        assert!(blitz_doc.sync_all_attributes(&link));
        blitz_doc.validate_mirror_integrity().unwrap();

        let node_id = blitz_doc
            .blitz_node_id_for_dom(&link)
            .expect("link should be mapped");
        let element = blitz_doc.inner.get_node(node_id).unwrap();
        let blitz_attrs = blitz_attrs_to_map(element.data.downcast_element().unwrap());
        assert_eq!(
            blitz_attrs.get("rel").map(String::as_str),
            Some("stylesheet")
        );
        assert_eq!(blitz_attrs.get("href").map(String::as_str), Some("/b.css"));
        assert_eq!(blitz_attrs.get("data-fresh").map(String::as_str), Some("1"));
        assert!(!blitz_attrs.contains_key("data-stale"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn debug_mirror_integrity_accepts_synced_shadow_root() {
        let host = Node::element("x-host", Vec::new());
        let document = document_with_body_children(vec![host.clone()]);
        let mut blitz_doc =
            BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
                .expect("Blitz document should build");

        let shadow_root =
            Node::document_fragment(vec![Node::element("span", vec![Node::text("shadow")])]);
        if let Node::Element(host_el) = &mut *host.borrow_mut() {
            host_el.shadow_root = Some(shadow_root.clone());
        }
        set_parent(&shadow_root, &host);
        crate::dom::reparent_subtree(&shadow_root);

        assert!(blitz_doc.sync_attach_shadow_root(&host, &shadow_root, "open"));
        blitz_doc.validate_mirror_integrity().unwrap();
        assert!(blitz_doc.blitz_node_id_for_dom(&shadow_root).is_some());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn sync_shadow_root_replaces_previously_mirrored_light_children() {
        let light = Node::element("span", vec![Node::text("light")]);
        let host = Node::element("x-host", vec![light.clone()]);
        let document = document_with_body_children(vec![host.clone()]);
        let mut blitz_doc =
            BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
                .expect("Blitz document should build");

        assert!(blitz_doc.blitz_node_id_for_dom(&light).is_some());
        let shadow_root =
            Node::document_fragment(vec![Node::element("strong", vec![Node::text("shadow")])]);
        if let Node::Element(host_el) = &mut *host.borrow_mut() {
            host_el.shadow_root = Some(shadow_root.clone());
        }
        set_parent(&shadow_root, &host);
        crate::dom::reparent_subtree(&shadow_root);

        assert!(blitz_doc.sync_attach_shadow_root(&host, &shadow_root, "open"));
        blitz_doc.validate_mirror_integrity().unwrap();
        assert!(blitz_doc.blitz_node_id_for_dom(&light).is_none());
        assert!(blitz_doc.blitz_node_id_for_dom(&shadow_root).is_some());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn initial_snapshot_uses_synthetic_container_for_existing_shadow_root() {
        let host = Node::element("x-host", Vec::new());
        let shadow_root =
            Node::document_fragment(vec![Node::element("span", vec![Node::text("shadow")])]);
        if let Node::Element(host_el) = &mut *host.borrow_mut() {
            host_el.shadow_root = Some(shadow_root.clone());
        }
        set_parent(&shadow_root, &host);
        crate::dom::reparent_subtree(&shadow_root);
        let document = document_with_body_children(vec![host]);

        let blitz_doc = BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
            .expect("Blitz document should build");
        blitz_doc.validate_mirror_integrity().unwrap();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn debug_mirror_integrity_reports_corrupt_reverse_mapping() {
        let document = document_with_body_children(vec![Node::element("p", vec![Node::text("x")])]);
        let mut blitz_doc =
            BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
                .expect("Blitz document should build");

        let root_id = blitz_doc.inner.root_node().id;
        blitz_doc.blitz_to_legacy.remove(&root_id);

        let error = blitz_doc.validate_mirror_integrity().unwrap_err();
        assert_eq!(error.operation, "manual validation");
        assert_eq!(error.blitz_node, Some(root_id));
        assert!(
            error
                .message
                .contains("legacy_to_blitz entry has no reverse")
        );
    }

    #[test]
    fn mirror_mutation_trace_records_monotonic_operation_ids() {
        let item = Node::element_with_attributes("p", attr("id", "item"), vec![Node::text("old")]);
        let document = document_with_body_children(vec![item.clone()]);
        let mut blitz_doc =
            BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
                .expect("Blitz document should build");

        if let Node::Element(item_el) = &mut *item.borrow_mut() {
            item_el
                .attributes
                .insert("data-state".to_string(), "ready".to_string());
        }
        assert!(blitz_doc.sync_set_attribute(&item, "data-state", "ready"));
        let first = blitz_doc
            .last_mirror_mutation_trace()
            .expect("trace should be recorded")
            .clone();
        assert_eq!(first.op_id, 1);
        assert_eq!(first.op_name, "sync_set_attribute");
        assert_eq!(first.result, MirrorMutationResult::Succeeded);
        assert_eq!(first.failure, None);
        assert_eq!(first.legacy_node, Some(legacy_node_key(&item)));
        assert!(first.blitz_node.is_some());

        if let Node::Element(item_el) = &mut *item.borrow_mut() {
            item_el.attributes.remove("data-state");
        }
        assert!(blitz_doc.sync_remove_attribute(&item, "data-state"));
        let second = blitz_doc
            .last_mirror_mutation_trace()
            .expect("trace should be recorded");
        assert_eq!(second.op_id, first.op_id + 1);
        assert_eq!(second.op_name, "sync_remove_attribute");
        assert_eq!(second.result, MirrorMutationResult::Succeeded);
        assert_eq!(second.failure, None);
    }

    #[test]
    fn mirror_mutation_trace_records_missing_mapping_failures() {
        let document = document_with_body_children(vec![Node::element("p", vec![Node::text("x")])]);
        let mut blitz_doc =
            BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
                .expect("Blitz document should build");
        let orphan = Node::element("orphan", Vec::new());
        let child = Node::element("child", Vec::new());

        assert!(!blitz_doc.sync_append_child(&orphan, &child));
        let trace = blitz_doc
            .last_mirror_mutation_trace()
            .expect("failed sync should be traced");
        assert_eq!(trace.op_id, 1);
        assert_eq!(trace.op_name, "sync_append_child");
        assert_eq!(trace.result, MirrorMutationResult::Failed);
        assert_eq!(trace.failure, Some(MirrorMutationFailure::MissingMapping));
        assert_eq!(trace.parent, Some(legacy_node_key(&orphan)));
        assert_eq!(trace.child, Some(legacy_node_key(&child)));
        assert_eq!(trace.blitz_node, None);
    }

    #[test]
    fn scrolling_paints_content_below_the_first_screen() {
        let document = document_with_body_children(vec![
            styled_div("height:5000px"),
            styled_div("height:100px;background:red"),
        ]);
        let mut blitz_doc =
            BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
                .expect("Blitz document should build");
        let mut draws_at = |y: f64| {
            let mut scene = Scene::new();
            blitz_doc.set_scroll_y(y);
            assert_eq!(
                blitz_doc.paint_to_scene(&mut scene, 800, 600),
                PaintResult::PaintedCurrentFrame
            );
            scene.encoding().draw_tags.len()
        };

        let top = draws_at(0.0);
        assert!(draws_at(4800.0) > top, "the box in view is painted");
        assert_eq!(draws_at(0.0), top);
    }

    #[test]
    fn fixed_boxes_stay_in_the_viewport_when_it_scrolls() {
        // Nested, so the fixed box is hoisted to the root element; with and
        // without a z-index, which paint through different paths.
        for z_index in ["auto", "1"] {
            let header = Node::element_with_attributes(
                "div",
                attr(
                    "style",
                    &format!("position:fixed;top:0;left:0;width:100px;height:50px;background:red;z-index:{z_index}"),
                ),
                Vec::new(),
            );
            let document = document_with_body_children(vec![Node::element(
                "div",
                vec![header.clone(), styled_div("height:5000px")],
            )]);
            let mut blitz_doc =
                BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
                    .expect("Blitz document should build");
            let mut draws_at = |y: f64| {
                let mut scene = Scene::new();
                blitz_doc.set_scroll_y(y);
                assert_eq!(
                    blitz_doc.paint_to_scene(&mut scene, 800, 600),
                    PaintResult::PaintedCurrentFrame
                );
                scene.encoding().draw_tags.len()
            };

            let top = draws_at(0.0);
            assert_eq!(draws_at(3000.0), top, "z-index {z_index}: the fixed box is painted");
            // Hit testing takes document coordinates, like the window's clicks.
            let hit = blitz_doc.hit_test_dom_node(10.0, 3010.0);
            assert!(
                hit.is_some_and(|node| Rc::ptr_eq(&node, &header)),
                "z-index {z_index}: the fixed box is hit"
            );
        }
    }

    #[test]
    fn paint_to_scene_reports_painted_current_frame_on_success() {
        let document = document_with_body_children(vec![Node::element("p", vec![Node::text("x")])]);
        let mut blitz_doc =
            BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
                .expect("Blitz document should build");
        let mut scene = Scene::new();

        assert_eq!(
            blitz_doc.paint_to_scene(&mut scene, 800, 600),
            PaintResult::PaintedCurrentFrame
        );
    }

    #[test]
    fn paint_failure_state_distinguishes_recoverable_from_unhealthy() {
        let document = document_with_body_children(vec![Node::element("p", vec![Node::text("x")])]);
        let mut blitz_doc =
            BlitzDocument::try_from_dom(&document, None, &test_identity(), 800, 600)
                .expect("Blitz document should build");

        assert_eq!(
            blitz_doc.finish_paint_attempt("test", false),
            PaintResult::FailedRecoverable
        );

        for _ in 1..MAX_CONSECUTIVE_PANICS {
            let _ = blitz_doc.finish_paint_attempt("test", false);
        }
        assert_eq!(
            blitz_doc.paint_failure_result("test"),
            PaintResult::FailedUnhealthy
        );
        assert!(!blitz_doc.healthy);

        assert_eq!(
            blitz_doc.finish_paint_attempt("test", true),
            PaintResult::PaintedCurrentFrame
        );
        assert!(blitz_doc.healthy);
        assert_eq!(blitz_doc.consecutive_panics, 0);
    }

    #[test]
    fn html_elements_stay_html_outside_foreign_content() {
        assert_eq!(element_qual_name_from_str("a", &ns!(html)).ns, ns!(html));
        assert_eq!(element_qual_name_from_str("div", &ns!(html)).ns, ns!(html));
    }

    #[test]
    fn svg_and_mathml_roots_enter_foreign_namespaces() {
        assert_eq!(element_qual_name_from_str("svg", &ns!(html)).ns, ns!(svg));
        assert_eq!(element_qual_name_from_str("circle", &ns!(svg)).ns, ns!(svg));
        assert_eq!(
            element_qual_name_from_str("math", &ns!(html)).ns,
            ns!(mathml)
        );
        assert_eq!(
            element_qual_name_from_str("mi", &ns!(mathml)).ns,
            ns!(mathml)
        );
    }

    #[test]
    fn foreign_object_children_return_to_html_namespace() {
        let foreign = element_qual_name_from_str("foreignObject", &ns!(svg));
        let child_ns = namespace_for_children("foreignObject", &foreign.ns);
        assert_eq!(foreign.ns, ns!(svg));
        assert_eq!(element_qual_name_from_str("div", &child_ns).ns, ns!(html));
    }

    #[test]
    fn prefixed_foreign_attrs_get_real_namespaces() {
        let xlink = attr_qual_name_from_str("xlink:href");
        assert_eq!(xlink.prefix, Some(namespace_prefix!("xlink")));
        assert_eq!(xlink.ns, ns!(xlink));
        assert_eq!(xlink.local, local_name!("href"));

        let xmlns = attr_qual_name_from_str("xmlns:xlink");
        assert_eq!(xmlns.prefix, Some(namespace_prefix!("xmlns")));
        assert_eq!(xmlns.ns, ns!(xmlns));
        assert_eq!(xmlns.local, local_name!("xlink"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn debug_attr_names_round_trip_prefixed_names() {
        assert_eq!(
            attr_qual_name_to_string(&attr_qual_name_from_str("xlink:href")),
            "xlink:href"
        );
        assert_eq!(
            attr_qual_name_to_string(&attr_qual_name_from_str("xml:lang")),
            "xml:lang"
        );
        assert_eq!(
            attr_qual_name_to_string(&attr_qual_name_from_str("class")),
            "class"
        );
    }

    #[test]
    fn remove_blitz_subtree_mapping_removes_dom_subtree_recursively() {
        let removed_text = Node::text("old");
        let removed = Node::element("p", vec![removed_text.clone()]);
        let retained = Node::element("span", vec![Node::text("new")]);

        let mut legacy_to_blitz = BTreeMap::new();
        legacy_to_blitz.insert(legacy_node_key(&removed), NodeId::from_u64(2));
        legacy_to_blitz.insert(legacy_node_key(&removed_text), NodeId::from_u64(3));
        legacy_to_blitz.insert(legacy_node_key(&retained), NodeId::from_u64(4));

        let mut blitz_to_legacy = BTreeMap::new();
        blitz_to_legacy.insert(NodeId::from_u64(2), removed.clone());
        blitz_to_legacy.insert(NodeId::from_u64(3), removed_text.clone());
        blitz_to_legacy.insert(NodeId::from_u64(4), retained.clone());

        remove_blitz_subtree_mapping(NodeId::from_u64(2), &mut legacy_to_blitz, &mut blitz_to_legacy);

        assert!(!legacy_to_blitz.contains_key(&legacy_node_key(&removed)));
        assert!(!legacy_to_blitz.contains_key(&legacy_node_key(&removed_text)));
        assert!(!blitz_to_legacy.contains_key(&NodeId::from_u64(2)));
        assert!(!blitz_to_legacy.contains_key(&NodeId::from_u64(3)));
        assert_eq!(legacy_to_blitz.get(&legacy_node_key(&retained)), Some(&NodeId::from_u64(4)));
        assert!(blitz_to_legacy.contains_key(&NodeId::from_u64(4)));
    }

    fn styled_document(css: &str, body_children: Vec<NodePtr>) -> NodePtr {
        let document = Node::document(vec![Node::element(
            "html",
            vec![
                Node::element("head", vec![Node::element("style", vec![Node::text(css)])]),
                Node::element("body", body_children),
            ],
        )]);
        crate::dom::reparent_subtree(&document);
        document
    }

    fn laid_out(document: &NodePtr) -> BlitzDocument {
        let mut blitz_doc = BlitzDocument::try_from_dom(document, None, &test_identity(), 800, 600)
            .expect("Blitz document should build");
        assert!(blitz_doc.perform_layout());
        blitz_doc
    }

    fn with_shadow_root(host: &NodePtr, shadow_children: Vec<NodePtr>) {
        let shadow_root = Node::document_fragment(shadow_children);
        if let Node::Element(host_el) = &mut *host.borrow_mut() {
            host_el.shadow_root = Some(shadow_root.clone());
        }
        set_parent(&shadow_root, host);
        crate::dom::reparent_subtree(&shadow_root);
    }

    #[test]
    fn abspos_root_beside_display_none_siblings_spans_viewport() {
        // Regression (YouTube home): <body> held only display:none <script>s
        // plus an absolutely positioned `ytd-app{left:0;right:0}`. The
        // display:none children left the body classified as an inline root,
        // so the app root was laid out as a shrink-to-fit inline box.
        let app = Node::element(
            "x-app",
            vec![Node::element_with_attributes("div", attr("id", "bar"), Vec::new())],
        );
        let document = styled_document(
            "body{margin:0} script{display:none} \
             x-app{display:block;position:absolute;left:0;right:0;top:0} \
             #bar{display:block;height:10px}",
            vec![
                Node::element("script", Vec::new()),
                app.clone(),
                Node::element("script", Vec::new()),
            ],
        );
        let blitz_doc = laid_out(&document);

        let metrics = blitz_doc.dom_node_layout_metrics(&app).unwrap();
        assert_eq!(metrics.width, 800.0);
    }

    #[test]
    fn display_contents_shadow_container_keeps_host_a_block_container() {
        // Regression: a host's only Blitz child is the `display: contents`
        // synthetic shadow container. Its block children must be classified
        // through it, not treated as inline boxes laid out side by side.
        let host = Node::element("x-host", Vec::new());
        let first = Node::element_with_attributes("div", attr("class", "a"), Vec::new());
        let second = Node::element_with_attributes("div", attr("class", "b"), Vec::new());
        with_shadow_root(&host, vec![first.clone(), second.clone()]);
        let document = styled_document(
            "body{margin:0} x-host{display:block} \
             .a{display:block;height:10px} .b{display:block;height:20px}",
            vec![host],
        );
        let blitz_doc = laid_out(&document);

        let a = blitz_doc.dom_node_layout_metrics(&first).unwrap();
        let b = blitz_doc.dom_node_layout_metrics(&second).unwrap();
        assert_eq!((a.x, a.width), (0.0, 800.0));
        assert_eq!((b.x, b.y, b.width), (0.0, a.y + 10.0, 800.0));
    }

    #[test]
    fn child_combinator_matches_through_synthetic_shadow_container() {
        // ShadyDOM-scoped CSS (`ytd-page-manager > .ytd-page-manager`)
        // expects shadow content to be the host's direct children.
        let host = Node::element("x-host", Vec::new());
        let item = Node::element_with_attributes("div", attr("class", "item"), Vec::new());
        with_shadow_root(&host, vec![item.clone()]);
        let document = styled_document(
            "body{margin:0} x-host{display:block} \
             x-host > .item{display:block;width:123px;height:5px}",
            vec![host],
        );
        let blitz_doc = laid_out(&document);

        assert_eq!(blitz_doc.dom_node_layout_metrics(&item).unwrap().width, 123.0);
    }

    #[test]
    fn fixed_box_is_anchored_to_viewport_not_parent() {
        // Taffy positions `position: fixed` like `absolute` against the layout
        // parent; a parent pushed down by a (collapsed) margin must not drag
        // a `top: 0` fixed header down with it.
        let bar = Node::element_with_attributes("div", attr("id", "bar"), Vec::new());
        let wrap = Node::element_with_attributes(
            "div",
            attr("id", "wrap"),
            vec![
                bar.clone(),
                Node::element_with_attributes("div", attr("id", "inner"), Vec::new()),
            ],
        );
        let document = styled_document(
            "body{margin:0} #wrap{display:block;margin-top:56px;margin-left:30px} \
             #inner{display:block;height:10px} \
             #bar{display:block;position:fixed;top:0;right:0;width:100px;height:20px}",
            vec![wrap.clone()],
        );
        let blitz_doc = laid_out(&document);

        let wrap_metrics = blitz_doc.dom_node_layout_metrics(&wrap).unwrap();
        assert_eq!((wrap_metrics.x, wrap_metrics.y), (30.0, 56.0));
        let bar_metrics = blitz_doc.dom_node_layout_metrics(&bar).unwrap();
        assert_eq!((bar_metrics.x, bar_metrics.y), (700.0, 0.0));
    }

    #[test]
    fn layout_queries_on_text_and_comment_nodes_do_not_panic() {
        // Scrolling measures `document_height`, which walks every child,
        // text and comment nodes included. Those have no layout box; reading
        // one used to panic in blitz-dom's `Node::layout_data`.
        let text = Node::text("tall text".to_string());
        let block = Node::element_with_attributes("div", attr("id", "block"), vec![text.clone()]);
        let comment = Node::comment("note".to_string());
        let document = styled_document(
            "body{margin:0} #block{height:300px}",
            vec![block, comment],
        );
        let blitz_doc = laid_out(&document);

        assert_eq!(blitz_doc.document_height(), 300.0);
        assert_eq!(blitz_doc.dom_node_layout_metrics(&text).map(|m| m.width), Some(0.0));
    }

    #[test]
    fn stylesheet_load_for_removed_node_is_ignored() {
        // Scripts can remove a <link> before its stylesheet finishes loading;
        // the late response must not panic and poison later frames.
        let mut blitz_doc = laid_out(&styled_document("body{margin:0}", Vec::new()));
        let doc = &mut blitz_doc.inner;
        let root_id = doc.root_node().id;
        let link_id = {
            let mut mutator = doc.mutate();
            let id = mutator.create_element(element_qual_name_from_str("link", &ns!(html)), Vec::new());
            mutator.append_children(root_id, &[id]);
            mutator.remove_and_drop_node(id);
            id
        };
        let sheet = doc.make_stylesheet("div{color:red}", style::stylesheets::Origin::Author);
        doc.load_resource(blitz_dom::net::ResourceLoadResponse {
            request_id: 0,
            node_id: Some(link_id),
            resolved_url: None,
            result: Ok(blitz_dom::net::Resource::Css(sheet)),
        });

        assert!(blitz_doc.perform_layout());
    }

    #[test]
    fn request_bytes_retries_after_failure_and_coalesces_in_flight_per_profile() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;
        use std::time::Duration;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let retry_hits = Arc::new(AtomicUsize::new(0));
        let coalesce_hits = Arc::new(AtomicUsize::new(0));
        let retry_hits_srv = Arc::clone(&retry_hits);
        let coalesce_hits_srv = Arc::clone(&coalesce_hits);

        let server = std::thread::spawn(move || {
            let mut workers = Vec::new();
            // Expect: 2 requests to /flaky + 2 requests to /coalesce (1 per profile).
            for stream in listener.incoming().take(4) {
                let mut stream = stream.expect("accept");
                let retry_hits_srv = Arc::clone(&retry_hits_srv);
                let coalesce_hits_srv = Arc::clone(&coalesce_hits_srv);
                workers.push(std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line);
                    loop {
                        let mut hdr = String::new();
                        if reader.read_line(&mut hdr).unwrap_or(0) == 0 || hdr == "\r\n" {
                            break;
                        }
                    }
                    if line.contains("/flaky") {
                        let n = retry_hits_srv.fetch_add(1, Ordering::SeqCst);
                        if n == 0 {
                            let _ = stream.write_all(
                                b"HTTP/1.1 500 Internal Server Error\r\ncontent-length: 3\r\ncache-control: no-store\r\nconnection: close\r\n\r\nerr",
                            );
                        } else {
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\ncache-control: no-store\r\nconnection: close\r\n\r\nok",
                            );
                        }
                    } else {
                        coalesce_hits_srv.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(80));
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-length: 6\r\ncache-control: no-store\r\nconnection: close\r\n\r\nshared",
                        );
                    }
                }));
            }
            for w in workers {
                let _ = w.join();
            }
        });

        let caps = crate::identity::Capabilities::all();
        let id_a = Identity::new(
            "did:aurora:profile-a".to_string(),
            "a".to_string(),
            crate::identity::IdentityKind::Human,
            caps.clone(),
        );
        let id_b = Identity::new(
            "did:aurora:profile-b".to_string(),
            "b".to_string(),
            crate::identity::IdentityKind::Human,
            caps,
        );

        // 1. First request fails (500), second request retries and succeeds (200).
        let flaky_url = format!("http://127.0.0.1:{port}/flaky");
        let (tx1, rx1) = mpsc::channel();
        request_bytes(flaky_url.clone(), &id_a, Box::new(move |b, ok| { let _ = tx1.send((b, ok)); }));
        let (b1, ok1) = rx1.recv_timeout(Duration::from_secs(5)).expect("first");
        assert!(!ok1);
        assert!(b1.is_empty());

        let (tx2, rx2) = mpsc::channel();
        request_bytes(flaky_url, &id_a, Box::new(move |b, ok| { let _ = tx2.send((b, ok)); }));
        let (b2, ok2) = rx2.recv_timeout(Duration::from_secs(5)).expect("retry");
        assert!(ok2);
        assert_eq!(b2.as_ref(), b"ok");
        assert_eq!(retry_hits.load(Ordering::SeqCst), 2);

        // 2. Two simultaneous requests for profile A coalesce into 1 upstream hit,
        //    while profile B gets its own upstream hit (no cross-profile coalescing).
        let coalesce_url = format!("http://127.0.0.1:{port}/coalesce");
        let (txa1, rxa1) = mpsc::channel();
        let (txa2, rxa2) = mpsc::channel();
        let (txb, rxb) = mpsc::channel();
        request_bytes(coalesce_url.clone(), &id_a, Box::new(move |b, ok| { let _ = txa1.send((b, ok)); }));
        request_bytes(coalesce_url.clone(), &id_a, Box::new(move |b, ok| { let _ = txa2.send((b, ok)); }));
        request_bytes(coalesce_url, &id_b, Box::new(move |b, ok| { let _ = txb.send((b, ok)); }));

        for rx in [rxa1, rxa2, rxb] {
            let (bytes, ok) = rx.recv_timeout(Duration::from_secs(5)).expect("coalesced");
            assert!(ok);
            assert_eq!(bytes.as_ref(), b"shared");
        }
        assert_eq!(coalesce_hits.load(Ordering::SeqCst), 2);
        server.join().expect("server done");
    }

    #[test]
    fn idle_redraw_and_unchanged_viewport_add_no_layout_generation() {
        let mut blitz_doc = laid_out(&styled_document("body{margin:0} div{height:20px}", vec![
            Node::element("div", Vec::new()),
        ]));
        let gen_after_load = blitz_doc.layout_generation();
        let mut scene = Scene::new();
        assert_eq!(
            blitz_doc.paint_to_scene(&mut scene, 800, 600),
            PaintResult::PaintedCurrentFrame
        );
        assert_eq!(blitz_doc.layout_generation(), gen_after_load);

        // Same viewport dimensions must be a no-op and add no layout generation.
        assert!(blitz_doc.set_viewport(800, 600));
        assert!(blitz_doc.ensure_resolved());
        assert_eq!(
            blitz_doc.paint_to_scene(&mut scene, 800, 600),
            PaintResult::PaintedCurrentFrame
        );
        assert_eq!(blitz_doc.layout_generation(), gen_after_load);

        // Changing viewport dimensions triggers exactly one resolve.
        assert!(blitz_doc.set_viewport(1024, 600));
        assert_eq!(
            blitz_doc.paint_to_scene(&mut scene, 1024, 600),
            PaintResult::PaintedCurrentFrame
        );
        assert_eq!(blitz_doc.layout_generation(), gen_after_load + 1);
    }
}
