#![cfg_attr(not(any(feature = "v8", test)), allow(dead_code))]

mod animation;
mod attrs;
mod build;
mod computed_style;
mod geometry;
mod integrity;
mod interface_fields;
mod loaders;
mod mapping;
mod net;
mod page_text;
mod paint;
mod queries;
mod scroll;
mod stylesheets;
mod text_fields;
mod tree_edits;
mod video;

#[cfg(test)]
mod tests_controls;
#[cfg(test)]
mod tests_fragments;
#[cfg(test)]
mod tests_layout;
#[cfg(test)]
mod tests_mirror;
#[cfg(test)]
mod tests_paint_net;
#[cfg(test)]
mod tests_requests;
#[cfg(test)]
mod tests_stacking;
#[cfg(test)]
mod tests_transforms;

pub(crate) use animation::AnimationEvent;
pub(crate) use build::fonts;
pub use loaders::{ImageLoad, StylesheetLoad, TextLoad};
#[cfg(test)]
pub use mapping::MirrorMutationResult;
pub use mapping::MirrorMutationTrace;
pub(crate) use stylesheets::SheetKey;
pub(crate) use text_fields::{LayoutMove, MASK, ShownText, masked};

use blitz_dom::{BaseDocument, NodeId};

use crate::dom::NodePtr;
use crate::identity::Identity;
use crate::media::gpu_yuv::PendingGpuVideoFrame;
use crate::media::video_frame::DecodedVideoFrame;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Instant;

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
    net_state: Arc<net::NetResourceState>,
    /// Where the document's animation timeline starts.
    created: Instant,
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
    /// What text fields show that were typed in, changed by script or focused.
    shown_fields: BTreeMap<NodeId, ShownText>,
    /// The mouse button went down on a text field and is still held.
    field_drag: Option<text_fields::FieldDrag>,
    scripted_sheets: stylesheets::ScriptedSheets,
}

/// Pseudo-element targets supported by `getComputedStyle(elt, pseudoElt)`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum ComputedPseudo {
    Before,
    After,
}
