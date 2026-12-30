//! Clicks in quick succession at the same spot: double and triple clicks.

use std::time::{Duration, Instant};

/// How soon the next press has to come, and how near, in pixels.
const PAUSE: Duration = Duration::from_millis(500);
const DISTANCE: f64 = 4.0;

#[derive(Default)]
pub(in crate::window) struct Clicks {
    last: Option<(Instant, f64, f64)>,
    count: u32,
}

impl Clicks {
    /// The button went down: returns how many presses in a row that makes.
    pub(super) fn press(&mut self, now: Instant, x: f64, y: f64) -> u32 {
        let again = self.last.is_some_and(|(then, last_x, last_y)| {
            now.duration_since(then) <= PAUSE && (x - last_x).hypot(y - last_y) <= DISTANCE
        });
        self.last = Some((now, x, y));
        self.count = if again { self.count + 1 } else { 1 };
        self.count
    }

    /// The count of the press that was last.
    pub(super) fn count(&self) -> u32 {
        self.count
    }
}

#[cfg(test)]
mod tests {
    use super::{Clicks, Duration, Instant};

    #[test]
    fn quick_presses_at_one_spot_count_up() {
        let (mut clicks, start) = (Clicks::default(), Instant::now());
        let mut press = |ms, x| clicks.press(start + Duration::from_millis(ms), x, 10.0);
        assert_eq!(press(0, 10.0), 1);
        assert_eq!(press(200, 12.0), 2);
        assert_eq!(press(600, 11.0), 3);
        assert_eq!(press(700, 30.0), 1);
        assert_eq!(press(1300, 30.0), 1);
    }
}
