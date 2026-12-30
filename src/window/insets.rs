use crate::render::ViewportSize;

/// Room that the browser takes around the page, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Insets {
    pub(crate) left: f32,
    pub(crate) top: f32,
    pub(crate) right: f32,
    pub(crate) bottom: f32,
}

impl Insets {
    /// Nothing but the page: in fullscreen, and without a window.
    pub(crate) const NONE: Self = Self {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    };

    /// The sidebar, and a margin at the other sides.
    pub(crate) const BROWSER: Self = Self {
        left: 248.0,
        top: 8.0,
        right: 8.0,
        bottom: 8.0,
    };

    /// The size of the page in a window of that size.
    pub(crate) fn page_size(self, window: ViewportSize) -> ViewportSize {
        ViewportSize {
            width: (window.width - self.left - self.right).max(1.0),
            height: (window.height - self.top - self.bottom).max(1.0),
        }
    }
}
