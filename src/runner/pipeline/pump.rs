use crate::runner::event_loop::{EventLoopPhase, run_event_loop_turn};
use std::env;
use std::time::Duration;

/// Drive the JS event loop toward quiescence after a script or lifecycle step.
///
/// This intentionally uses wall-clock `Instant::now()` instead of teleporting a
/// virtual clock to each scheduled deadline. Timers and rAF callbacks therefore
/// run only when real time has advanced far enough, which keeps ordering closer
/// to a browser event loop and avoids simulating an SPA to quiescence in a burst.
pub(super) fn pump_ready_work(
    runtime: &mut dyn crate::js_engine::JsRuntime,
    allow_media_playback: bool,
) {
    const FRAME: Duration = Duration::from_millis(16);
    const VIRTUAL_TURN_COST: Duration = Duration::from_millis(1);
    const ACTIVE_MEDIA_GRACE: Duration = Duration::from_millis(200);
    let explicit_boot_ms = env::var("AURORA_BOOT_REAL_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok());
    let real_budget = Duration::from_millis(explicit_boot_ms.unwrap_or(500));
    let media_budget = if allow_media_playback && explicit_boot_ms.is_none() {
        real_budget.max(Duration::from_millis(10_000))
    } else {
        real_budget
    };

    let real_start = crate::clock::now();
    let mut next_frame = real_start;
    let mut media_grace_until = real_start;

    loop {
        let now = crate::clock::now();
        if allow_media_playback && runtime.has_active_media() {
            media_grace_until = now + ACTIVE_MEDIA_GRACE;
        }
        let active_budget = if allow_media_playback && now < media_grace_until {
            media_budget
        } else {
            real_budget
        };
        if now.duration_since(real_start) >= active_budget {
            break;
        }

        // Drive one event-loop turn through explicit, canonically-ordered phases
        // (Phase 7). The headless pump implements the JS-relevant phases; style,
        // layout, paint, and idle callbacks are window-loop concerns left as
        // no-ops here so the full turn ordering stays explicit.
        let raf_due = runtime.has_animation_frame_callbacks() && now >= next_frame;
        let fired_phases = run_event_loop_turn(|phase| match phase {
            EventLoopPhase::RunTask => {
                let ran_task = runtime.tick(now);
                let media_updated = now >= next_frame
                    && runtime.has_active_media()
                    && runtime.advance_media(now);
                ran_task || media_updated
            }
            // V8 drains microtasks at the end of each task, so this is implicit.
            EventLoopPhase::MicrotaskCheckpoint => false,
            EventLoopPhase::MutationObserverDelivery => runtime.deliver_mutation_records(),
            EventLoopPhase::ResizeObserverDelivery => false,
            EventLoopPhase::RequestAnimationFrame => {
                raf_due && runtime.drain_animation_frame_callbacks(now)
            }
            EventLoopPhase::StyleAndLayout => runtime.perform_style_and_layout(),
            EventLoopPhase::Paint => runtime.perform_paint(),
            EventLoopPhase::IdleCallbacks => false,
        });
        if raf_due || (now >= next_frame && runtime.has_active_media()) {
            next_frame = now + FRAME;
        }
        // On a standing virtual clock running a task takes no time, so a
        // setTimeout(0) chain would spin forever; charge each turn that ran
        // one a fixed cost so the budget still runs out.
        if crate::clock::is_standing() && !fired_phases.is_empty() {
            crate::clock::sleep(VIRTUAL_TURN_COST);
        }
        // Paint reports work on every turn. On a standing virtual clock a
        // paint-only turn must count as idle, or time never advances.
        let idle = fired_phases.is_empty()
            || (crate::clock::is_standing() && fired_phases == [EventLoopPhase::Paint]);
        if !idle {
            continue;
        }

        let next_timer = runtime.next_deadline();
        let next_raf = (runtime.has_animation_frame_callbacks() || runtime.has_active_media())
            .then_some(next_frame);
        let next = match (next_timer, next_raf) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        match next {
            Some(deadline) if deadline > now => {
                let remaining = active_budget.saturating_sub(now.duration_since(real_start));
                let sleep_for = deadline
                    .duration_since(now)
                    .min(remaining)
                    .min(Duration::from_millis(4));
                if sleep_for.is_zero() {
                    break;
                }
                crate::clock::sleep(sleep_for);
            }
            Some(_) => std::thread::yield_now(),
            None => break,
        }
    }
}
