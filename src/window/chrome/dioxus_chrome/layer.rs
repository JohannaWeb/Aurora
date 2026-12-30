use std::time::Duration;

use vello::Scene;

use crate::blitz_document::{BlitzDocument, PaintResult};
use crate::identity::Identity;

/// A part of the browser's interface: a document as large as the window. It
/// is only built again when its HTML or the window's size changes.
#[derive(Default)]
pub(super) struct Layer {
    html: String,
    size: (u32, u32),
    doc: Option<BlitzDocument>,
    /// What the document looks like now, if nothing changed since.
    scene: Option<Scene>,
    pointer: Option<(f32, f32)>,
}

impl Layer {
    /// Returns whether the document is a new one.
    pub(super) fn show(&mut self, html: String, size: (u32, u32), identity: &Identity) -> bool {
        if self.doc.is_some() && html == self.html && size == self.size {
            return false;
        }
        self.scene = None;
        self.doc = BlitzDocument::try_from_html(&html, None, identity, size.0, size.1);
        // Its images are small and part of the HTML; wait for them, or they
        // would flicker with every change.
        if let Some(doc) = self.doc.as_mut() {
            doc.wait_for_resources(Duration::from_millis(100));
        }
        self.html = html;
        self.size = size;
        self.point_at(self.pointer);
        true
    }

    pub(super) fn hide(&mut self) {
        *self = Self::default();
    }

    pub(super) fn doc(&mut self) -> Option<&mut BlitzDocument> {
        self.doc.as_mut()
    }

    /// Moves the pointer. Returns whether that changes how the layer looks.
    pub(super) fn point_at(&mut self, pointer: Option<(f32, f32)>) -> bool {
        self.pointer = pointer;
        let Some(doc) = self.doc.as_mut() else {
            return false;
        };
        let changed = match pointer {
            Some((x, y)) => doc.set_hover_to(x, y),
            None => doc.clear_hover(),
        };
        if changed {
            self.scene = None;
            // Buttons that only show under the pointer can be clicked at once.
            doc.ensure_resolved();
        }
        changed
    }

    pub(super) fn paint(&mut self, scene: &mut Scene) {
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        if doc.needs_repaint() {
            self.scene = None;
        }
        if self.scene.is_none() {
            let mut painted = Scene::new();
            let result = doc.paint_to_scene(&mut painted, self.size.0, self.size.1);
            if matches!(result, PaintResult::PaintedCurrentFrame) {
                self.scene = Some(painted);
            }
        }
        if let Some(painted) = &self.scene {
            scene.append(painted, None);
        }
    }
}
