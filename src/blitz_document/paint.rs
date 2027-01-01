use anyrender::PaintScene;
use anyrender_vello::VelloScenePainter;
use vello::Scene;

use std::panic::{self, AssertUnwindSafe};
use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use super::{BlitzDocument, MAX_CONSECUTIVE_PANICS, PaintResult, STYLO_TRAVERSAL_LOCK};

impl BlitzDocument {
    pub fn perform_layout(&mut self) -> bool {
        self.resolve_inner()
    }

    /// Re-runs Stylo style resolution and Taffy layout if DOM, attribute, or
    /// viewport changes happened since the last resolve.
    ///
    /// If the renderer broke off in the middle of a change, part of the page has
    /// wrong boxes or none until it is rebuilt, and measuring it would give
    /// script nonsense.
    pub fn ensure_resolved(&mut self) -> bool {
        if self.healthy && self.page.is_damaged() {
            log::warn!("Rebuilding the styles and boxes of a page after a broken change");
            let (width, height) = self.viewport_size;
            self.rebuild(width, height)
        } else if self.needs_repaint() {
            self.resolve_inner()
        } else {
            self.healthy
        }
    }

    /// True if style, layout, or network resources changed since the last paint.
    pub(crate) fn needs_repaint(&self) -> bool {
        self.needs_resolve || self.page.is_changed() || self.has_delivered_resources()
    }

    pub fn paint_to_scene(&mut self, scene: &mut Scene, width: u32, height: u32) -> PaintResult {
        if !self.ensure_resolved() {
            return self.paint_failure_result("resolving before paint");
        }
        let mut painter = VelloScenePainter::new(scene);
        let painted = catch_stylo_panic("painting Blitz document", || {
            let document = &mut *self.inner_mut();
            blitz_paint::paint_scene(&mut painter, document, 1.0, width, height, 0, 0);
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
            let document = &mut *self.inner_mut();
            blitz_paint::paint_scene(painter, document, 1.0, width, height, 0, 0);
        })
        .is_some();
        self.finish_paint_attempt("paint_with", painted)
    }

    pub(super) fn finish_paint_attempt(
        &mut self,
        context: &'static str,
        painted: bool,
    ) -> PaintResult {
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

    pub(super) fn paint_failure_result(&self, context: &'static str) -> PaintResult {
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

    pub(super) fn resolve_inner(&mut self) -> bool {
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
                self.inner_mut().resolve_at_frame_time();
            })
            .is_some()
        };
        if resolved {
            self.update_shown_fields();
            self.layout_generation += 1;
            self.needs_resolve = false;
            self.page.note_resolved();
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

pub(crate) fn catch_stylo_panic<T>(context: &str, f: impl FnOnce() -> T) -> Option<T> {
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
