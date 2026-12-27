//! The time CSS animations and transitions run on.

use std::time::Instant;

use blitz_traits::time::Timestamp;

use super::BlitzDocument;

impl BlitzDocument {
    /// Starts a frame at `now`: running animations and transitions move on to
    /// it when styles are next computed. Returns whether there are any.
    pub(crate) fn begin_frame(&mut self, now: Instant) -> bool {
        let time = Timestamp::from_duration(now.saturating_duration_since(self.created));
        if time > self.inner.frame_time() {
            self.inner.set_frame_time(time);
        }
        let animating = self.is_animating();
        self.needs_resolve |= animating;
        animating
    }

    pub(crate) fn is_animating(&self) -> bool {
        self.inner.is_animating()
    }
}
