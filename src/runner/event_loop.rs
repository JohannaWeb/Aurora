//! Explicit event-loop phases and single-owner frame scheduler.
//!
//! [`EventLoopPhase`] names the phases of one event-loop turn in the canonical
//! order of the HTML spec's processing model, [`run_event_loop_turn`] drives
//! them in that order, and [`FrameScheduler`] owns animation-frame deadlines
//! across every host (headless boot pump, interactive window, screenshot capture).

use crate::js_engine::EventLoopScheduler;
use std::time::{Duration, Instant};

/// Nominal 60 Hz frame cadence used to pace `requestAnimationFrame` callbacks.
pub const FRAME_INTERVAL: Duration = Duration::from_millis(16);

/// How long one turn keeps running tasks that are already due before it
/// moves on to the rendering steps: half a frame, so a `setTimeout(0)` chain
/// advances many times per frame, as in other browsers, while frames are
/// still produced on time.
pub const TASK_BUDGET: Duration = Duration::from_millis(8);

/// Most task batches one turn runs. Bounds a turn on a standing (virtual)
/// clock, where the budget never elapses.
const MAX_TASK_BATCHES: usize = 64;

/// A phase of one event-loop turn, in canonical (HTML processing model) order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventLoopPhase {
    /// Run one task (e.g. a due `setTimeout`/`setInterval` callback).
    RunTask,
    /// Drain the microtask queue (promise reactions). On V8 this is performed
    /// automatically at the end of each task, so the pump treats it as implicit.
    MicrotaskCheckpoint,
    /// Deliver queued `MutationObserver` records to their callbacks.
    MutationObserverDelivery,
    /// Deliver `ResizeObserver` callbacks. Not yet supported.
    ResizeObserverDelivery,
    /// Run `requestAnimationFrame` callbacks for this frame.
    RequestAnimationFrame,
    /// Recompute style and layout.
    StyleAndLayout,
    /// Paint the current frame.
    Paint,
    /// Run `requestIdleCallback` callbacks. Not yet supported.
    IdleCallbacks,
}

impl EventLoopPhase {
    /// The canonical order phases run within one event-loop turn: run a task,
    /// drain microtasks (where `MutationObserver` records are delivered), deliver
    /// observer callbacks, then the rendering steps (rAF -> style/layout -> paint),
    /// and finally idle work.
    pub const TURN_ORDER: [EventLoopPhase; 8] = [
        EventLoopPhase::RunTask,
        EventLoopPhase::MicrotaskCheckpoint,
        EventLoopPhase::MutationObserverDelivery,
        EventLoopPhase::ResizeObserverDelivery,
        EventLoopPhase::RequestAnimationFrame,
        EventLoopPhase::StyleAndLayout,
        EventLoopPhase::Paint,
        EventLoopPhase::IdleCallbacks,
    ];
}

/// Run one event-loop turn, invoking `run_phase` for each phase in canonical
/// order. Returns the phases that reported doing work, in the order they ran, so
/// the caller can decide whether the loop should keep spinning.
///
/// Ordering is fixed by [`EventLoopPhase::TURN_ORDER`]; callers cannot reorder
/// phases, which is what makes the scheduler's sequence explicit and testable.
pub fn run_event_loop_turn(
    mut run_phase: impl FnMut(EventLoopPhase) -> bool,
) -> Vec<EventLoopPhase> {
    let mut fired = Vec::new();
    for &phase in &EventLoopPhase::TURN_ORDER {
        if run_phase(phase) {
            fired.push(phase);
        }
    }
    fired
}

/// Summary of one scheduled event-loop turn.
#[derive(Debug, Default)]
pub struct TurnOutcome {
    /// Phases that performed real work, in canonical order.
    pub fired_phases: Vec<EventLoopPhase>,
    /// True if active media advanced a frame during this turn.
    pub media_advanced: bool,
    /// True if JS, observers, rAF, or layout dirtied DOM/layout state.
    pub needs_reflow: bool,
}

/// Single owner of event-loop phase ordering and animation-frame deadlines.
pub struct FrameScheduler {
    next_frame: Instant,
    frame_interval: Duration,
}

impl FrameScheduler {
    pub fn new(start: Instant) -> Self {
        Self {
            next_frame: start,
            frame_interval: FRAME_INTERVAL,
        }
    }

    /// Next instant at which a frame-paced callback (`requestAnimationFrame`
    /// or frame-paced media step) is allowed to fire.
    pub fn next_frame(&self) -> Instant {
        self.next_frame
    }

    /// Drive one canonical event-loop turn at `now`.
    ///
    /// Hosts supply their actual layout and paint callbacks. When `force_frame`
    /// is false, `requestAnimationFrame` callbacks only drain when
    /// `now >= self.next_frame`, and any frame queued during that drain waits
    /// until the next `self.next_frame` (`now + frame_interval`).
    pub fn run_turn(
        &mut self,
        now: Instant,
        runtime: &mut dyn EventLoopScheduler,
        force_frame: bool,
        mut on_style_and_layout: impl FnMut(&mut dyn EventLoopScheduler) -> bool,
        mut on_paint: impl FnMut(&mut dyn EventLoopScheduler) -> bool,
    ) -> TurnOutcome {
        let frame_due = force_frame || now >= self.next_frame;
        let mut media_advanced = false;
        // Before the tasks, so that a transition one of them starts begins
        // now and not at the last frame.
        let animating = frame_due && runtime.advance_animations(now);
        let mut ran_frame_step = animating;
        let mut ran_js_or_layout = animating;

        let fired_phases = run_event_loop_turn(|phase| match phase {
            EventLoopPhase::RunTask => {
                let ran_task = run_due_tasks(runtime, now);
                ran_js_or_layout |= ran_task;
                let media = frame_due && runtime.has_active_media() && runtime.advance_media(now);
                if media {
                    media_advanced = true;
                    ran_frame_step = true;
                }
                ran_task || media
            }
            // V8 drains microtasks at the end of each task.
            EventLoopPhase::MicrotaskCheckpoint => false,
            EventLoopPhase::MutationObserverDelivery => {
                let delivered = runtime.deliver_mutation_records();
                ran_js_or_layout |= delivered;
                delivered
            }
            EventLoopPhase::ResizeObserverDelivery => false,
            EventLoopPhase::RequestAnimationFrame => {
                if frame_due && runtime.has_animation_frame_callbacks() {
                    ran_frame_step = true;
                    let ran = runtime.drain_animation_frame_callbacks(now);
                    ran_js_or_layout |= ran;
                    ran
                } else {
                    false
                }
            }
            EventLoopPhase::StyleAndLayout => {
                let laid_out = on_style_and_layout(runtime);
                ran_js_or_layout |= laid_out;
                laid_out
            }
            EventLoopPhase::Paint => on_paint(runtime),
            EventLoopPhase::IdleCallbacks => false,
        });

        if ran_frame_step {
            self.next_frame = now + self.frame_interval;
        }

        let needs_reflow = ran_js_or_layout || runtime.take_needs_reflow();
        TurnOutcome {
            fired_phases,
            media_advanced,
            needs_reflow,
        }
    }

    /// When the next frame is due: the next one of the cadence for what changes
    /// with every frame, a later one for media that has nothing new by then.
    pub(crate) fn frame_deadline(
        &self,
        now: Instant,
        runtime: &dyn EventLoopScheduler,
    ) -> Option<Instant> {
        if runtime.has_animation_frame_callbacks() || runtime.is_animating() {
            return Some(self.next_frame);
        }
        let media = runtime.next_media_deadline(now)?;
        Some(media.max(self.next_frame))
    }

    /// Earliest future wakeup required for timers, pending animation frames,
    /// active media, or in-flight resource loads.
    pub fn next_deadline(
        &self,
        now: Instant,
        runtime: &dyn EventLoopScheduler,
        pending_load_poll: Duration,
    ) -> Option<Instant> {
        let next_timer = runtime.next_deadline();
        let next_frame = self.frame_deadline(now, runtime);
        let next_load = runtime.has_pending_loads().then(|| now + pending_load_poll);
        [next_timer, next_frame, next_load]
            .into_iter()
            .flatten()
            .min()
    }
}

/// Whether something on the page moves or runs with every frame.
pub(crate) fn needs_frames(runtime: &dyn EventLoopScheduler) -> bool {
    runtime.has_animation_frame_callbacks() || runtime.has_active_media() || runtime.is_animating()
}

/// Run the tasks that are due at `now`, then keep running tasks that become
/// due (a `setTimeout(0)` chain) until none is due or [`TASK_BUDGET`] is spent.
/// Tasks that are due when it is spent wait until after the rendering steps.
/// Delivers `MutationObserver` records between batches, as the microtask
/// checkpoint after each task would. On a standing virtual clock only the
/// first batch runs, and all of it, so replays keep their pacing.
fn run_due_tasks(runtime: &mut dyn EventLoopScheduler, now: Instant) -> bool {
    if crate::clock::is_standing() {
        return runtime.run_tasks(now, None);
    }
    let until = crate::clock::now() + TASK_BUDGET;
    let ran = runtime.run_tasks(now, Some(until));
    if !ran {
        return false;
    }
    for _ in 1..MAX_TASK_BATCHES {
        let at = crate::clock::now().max(now);
        if at >= until || !runtime.next_deadline().is_some_and(|due| due <= at) {
            break;
        }
        runtime.deliver_mutation_records();
        if !runtime.run_tasks(at, Some(until)) {
            break;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(phase: EventLoopPhase) -> usize {
        EventLoopPhase::TURN_ORDER
            .iter()
            .position(|p| *p == phase)
            .expect("phase is in TURN_ORDER")
    }

    #[test]
    fn turn_order_matches_html_event_loop_invariants() {
        use EventLoopPhase::*;
        assert!(pos(RunTask) < pos(MicrotaskCheckpoint));
        assert!(pos(MicrotaskCheckpoint) < pos(RequestAnimationFrame));
        assert!(pos(RunTask) < pos(MutationObserverDelivery));
        assert!(pos(MutationObserverDelivery) < pos(RequestAnimationFrame));
        assert!(pos(RequestAnimationFrame) < pos(StyleAndLayout));
        assert!(pos(StyleAndLayout) < pos(Paint));
        assert_eq!(pos(IdleCallbacks), EventLoopPhase::TURN_ORDER.len() - 1);
    }

    #[test]
    fn run_event_loop_turn_invokes_every_phase_in_canonical_order() {
        let mut seen = Vec::new();
        let fired = run_event_loop_turn(|phase| {
            seen.push(phase);
            true
        });
        assert_eq!(seen, EventLoopPhase::TURN_ORDER.to_vec());
        assert_eq!(fired, EventLoopPhase::TURN_ORDER.to_vec());
    }

    #[test]
    fn run_event_loop_turn_reports_only_phases_that_did_work_in_order() {
        use EventLoopPhase::*;
        let fired = run_event_loop_turn(|phase| matches!(phase, RunTask | RequestAnimationFrame));
        assert_eq!(fired, vec![RunTask, RequestAnimationFrame]);
    }
}
