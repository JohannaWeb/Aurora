//! What a title bar and borders do for other windows: this one has none.

use winit::window::ResizeDirection;

use crate::window::app::AuroraApp;

/// How wide the border is at which the window can be resized.
const EDGE: f64 = 5.0;
/// How far from a corner both of its sides move.
const CORNER: f64 = 18.0;

impl AuroraApp {
    /// The border that the pointer is on.
    pub(super) fn window_edge(&self) -> Option<ResizeDirection> {
        let window = self.window.as_ref().filter(|_| !self.fullscreen)?;
        let size = window.inner_size();
        let size = (f64::from(size.width), f64::from(size.height));
        edge_at((self.mouse_x, self.mouse_y), size).filter(|_| !window.is_maximized())
    }

    pub(super) fn drag_window_edge(&mut self, edge: ResizeDirection) {
        if let Some(window) = &self.window {
            let _ = window.drag_resize_window(edge);
        }
    }

    /// The primary button went down where the interface has nothing to click:
    /// that moves the window, and twice in a row it maximizes it.
    pub(super) fn press_window_background(&mut self) {
        if self.clicks.count() == 2 {
            self.toggle_maximized();
        } else if let Some(window) = &self.window {
            let _ = window.drag_window();
        }
    }

    pub(super) fn toggle_maximized(&mut self) {
        if let Some(window) = &self.window {
            window.set_maximized(!window.is_maximized());
        }
    }
}

fn edge_at((x, y): (f64, f64), (width, height): (f64, f64)) -> Option<ResizeDirection> {
    let is_inside = (0.0..width).contains(&x) && (0.0..height).contains(&y);
    let nearest = x.min(y).min(width - x).min(height - y);
    if !is_inside || nearest >= EDGE {
        return None;
    }
    let (west, east) = (x < CORNER, x >= width - CORNER);
    let (north, south) = (y < CORNER, y >= height - CORNER);
    Some(match (north, south, west, east) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::North,
        (_, true, ..) => ResizeDirection::South,
        (_, _, true, _) => ResizeDirection::West,
        _ => ResizeDirection::East,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borders_and_corners_resize_the_window() {
        let at = |x: f64, y: f64| edge_at((x, y), (1000.0, 700.0));
        assert_eq!(at(2.0, 300.0), Some(ResizeDirection::West));
        assert_eq!(at(998.0, 300.0), Some(ResizeDirection::East));
        assert_eq!(at(500.0, 0.0), Some(ResizeDirection::North));
        assert_eq!(at(500.0, 699.0), Some(ResizeDirection::South));
        // A corner is easier to hit than its two pixels.
        assert_eq!(at(12.0, 1.0), Some(ResizeDirection::NorthWest));
        assert_eq!(at(999.0, 690.0), Some(ResizeDirection::SouthEast));
        assert_eq!(at(12.0, 12.0), None);
        assert_eq!(at(500.0, 300.0), None);
        assert_eq!(at(-1.0, 300.0), None);
    }
}
