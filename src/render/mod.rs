pub mod headless;

/// The size of the window or of its content, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportSize {
    pub width: f32,
    pub height: f32,
}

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
