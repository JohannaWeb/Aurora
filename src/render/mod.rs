pub mod headless;

/// The size of the window or of its content, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportSize {
    pub width: f32,
    pub height: f32,
}

/// Why all styles and boxes of a page have to be made anew.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SnapshotRebuildReason {
    ExplicitDirty,
    MissingMapping,
    PaintFailure,
    InitialLoad,
}
