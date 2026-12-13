mod commands;
pub mod headless;
mod image_backend;

pub use commands::{BorderEdge, Bounds, DrawCommand, RenderBackend, Rgba};
pub use image_backend::ImageBackend;

/// Why the incremental Blitz mirror requested a full snapshot rebuild from the
/// authoritative DOM. Shared across JS, DOM, render, and window layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SnapshotRebuildReason {
    ExplicitDirty,
    MissingMapping,
    PaintFailure,
    #[cfg_attr(not(any(feature = "v8", test)), allow(dead_code))]
    SyncOperationFailed,
    InitialLoad,
}
