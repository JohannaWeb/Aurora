use crate::js_engine::EventLoopScheduler;
use crate::runner::event_loop::{EventLoopPhase, FrameScheduler, needs_frames};
use std::env;
use std::time::{Duration, Instant};

const VIRTUAL_TURN_COST: Duration = Duration::from_millis(1);
const ACTIVE_MEDIA_GRACE: Duration = Duration::from_millis(200);
const SLEEP_SLICE: Duration = Duration::from_millis(4);
const STANDING_LOAD_POLL_CAP: usize = 250;
/// The most real time one drain spends running work that is already due, so a
/// page that keeps queueing zero-delay timers cannot stall the boot.
const DRAIN_BUDGET: Duration = Duration::from_millis(50);

/// What boot does with the page's event loop between and after its scripts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BootPump {
    /// Run the work that is already due and return at once; the window's
    /// event loop runs the rest, as browsers run a page's timers alongside
    /// rendering rather than before the first frame.
    Drain,
    /// No event loop takes over (windowless runs that print the page and
    /// exit): wait for timers and loads, within the boot budgets.
    Settle,
}

/// Clock abstraction for [`pump_ready_work_with_clock`] so scheduler tests can
/// drive deterministic fake time without real sleeps.
pub(crate) trait PumpClock {
    fn now(&self) -> Instant;
    fn sleep(&mut self, duration: Duration);
    fn is_standing(&self) -> bool;
    /// Wait briefly for background I/O without consuming virtual clock time.
    fn wait_for_background_io(&mut self) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

struct SystemPumpClock;

impl PumpClock for SystemPumpClock {
    fn now(&self) -> Instant {
        crate::clock::now()
    }

    fn sleep(&mut self, duration: Duration) {
        crate::clock::sleep(duration);
    }

    fn is_standing(&self) -> bool {
        crate::clock::is_standing()
    }
}

/// Phase-count telemetry returned by [`pump_ready_work_with_clock`].
#[derive(Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) struct PumpStats {
    pub(crate) turns: usize,
    pub(crate) fired_phases: Vec<EventLoopPhase>,
    pub(crate) elapsed: Duration,
}

/// Run the JS event loop after a script or lifecycle step.
///
/// With [`BootPump::Drain`], runs only work that is due. With
/// [`BootPump::Settle`], drives it toward quiescence: exits when no work,
/// timers, animation frames, active media, or pending resource loads remain,
/// and sleeps until the next deadline otherwise, bounded by an overall budget
/// for busy pages.
pub(super) fn pump_ready_work(
    runtime: &mut dyn EventLoopScheduler,
    allow_media_playback: bool,
    boot: BootPump,
) {
    if boot == BootPump::Drain {
        drain_ready_work(runtime);
        return;
    }
    let explicit_boot_ms = env::var("AURORA_BOOT_REAL_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok());
    let real_budget = Duration::from_millis(explicit_boot_ms.unwrap_or(500));
    let media_budget = if allow_media_playback && explicit_boot_ms.is_none() {
        real_budget.max(Duration::from_millis(10_000))
    } else {
        real_budget
    };
    let mut clock = SystemPumpClock;
    let _ = pump_ready_work_with_clock(
        runtime,
        allow_media_playback,
        real_budget,
        media_budget,
        &mut clock,
    );
}

/// Run the work that is due now, for a short while at most.
pub(super) fn drain_ready_work(runtime: &mut dyn EventLoopScheduler) {
    let _ = drain_ready_work_with_clock(runtime, &mut SystemPumpClock);
}

/// Run turns while any phase has work that is due now, never sleeping for a
/// later timer, frame or load, and for at most [`DRAIN_BUDGET`].
pub(crate) fn drain_ready_work_with_clock(
    runtime: &mut dyn EventLoopScheduler,
    clock: &mut dyn PumpClock,
) -> PumpStats {
    let start = clock.now();
    let mut scheduler = FrameScheduler::new(start);
    let mut stats = PumpStats::default();
    loop {
        let now = clock.now();
        if now.duration_since(start) >= DRAIN_BUDGET {
            break;
        }
        let outcome = scheduler.run_turn(
            now,
            runtime,
            false,
            |rt| rt.perform_style_and_layout(),
            |_| false,
        );
        stats.turns += 1;
        if outcome.fired_phases.is_empty() {
            break;
        }
        stats.fired_phases.extend_from_slice(&outcome.fired_phases);
        if clock.is_standing() {
            clock.sleep(VIRTUAL_TURN_COST);
        }
    }
    stats.elapsed = clock.now().duration_since(start);
    stats
}

pub(crate) fn pump_ready_work_with_clock(
    runtime: &mut dyn EventLoopScheduler,
    allow_media_playback: bool,
    real_budget: Duration,
    media_budget: Duration,
    clock: &mut dyn PumpClock,
) -> PumpStats {
    let start = clock.now();
    let mut scheduler = FrameScheduler::new(start);
    let mut media_grace_until = start;
    let mut stats = PumpStats::default();
    let mut standing_load_polls = 0usize;

    loop {
        let now = clock.now();
        if allow_media_playback && runtime.has_active_media() {
            media_grace_until = now + ACTIVE_MEDIA_GRACE;
        }
        let active_budget = if allow_media_playback && now < media_grace_until {
            media_budget
        } else {
            real_budget
        };
        if now.duration_since(start) >= active_budget {
            break;
        }

        // Headless boot owns no window surface, so the Paint phase is a no-op
        // (`false`) rather than a fake acknowledgement.
        let outcome = scheduler.run_turn(
            now,
            runtime,
            false,
            |rt| rt.perform_style_and_layout(),
            |_| false,
        );
        stats.turns += 1;
        stats.fired_phases.extend_from_slice(&outcome.fired_phases);

        if !outcome.fired_phases.is_empty() {
            standing_load_polls = 0;
            // On a standing virtual clock running a task takes no time, so a
            // setTimeout(0) chain would spin forever; charge each active turn a
            // fixed cost so the overall budget still terminates busy pages.
            if clock.is_standing() {
                clock.sleep(VIRTUAL_TURN_COST);
            }
            continue;
        }

        let next_timer = runtime.next_deadline();
        // Decoders work in real time. On a standing clock, turn after turn
        // gives them some.
        let next_frame = if clock.is_standing() {
            needs_frames(runtime).then_some(scheduler.next_frame())
        } else {
            scheduler.frame_deadline(now, runtime)
        };
        let scheduled = [next_timer, next_frame].into_iter().flatten().min();

        if scheduled.is_none() && (runtime.has_pending_loads() || runtime.has_busy_workers()) {
            let remaining = active_budget.saturating_sub(now.duration_since(start));
            if remaining.is_zero() {
                break;
            }
            if clock.is_standing() {
                if standing_load_polls >= STANDING_LOAD_POLL_CAP {
                    break;
                }
                standing_load_polls += 1;
                clock.wait_for_background_io();
            } else {
                clock.sleep(remaining.min(SLEEP_SLICE));
            }
            continue;
        }

        match scheduled {
            Some(deadline) if deadline > now => {
                let remaining = active_budget.saturating_sub(now.duration_since(start));
                let sleep_for = deadline.duration_since(now).min(remaining).min(SLEEP_SLICE);
                if sleep_for.is_zero() {
                    break;
                }
                clock.sleep(sleep_for);
            }
            Some(_) => {
                if clock.is_standing() {
                    clock.sleep(VIRTUAL_TURN_COST);
                } else {
                    std::thread::yield_now();
                }
            }
            None => break,
        }
    }

    stats.elapsed = clock.now().duration_since(start);
    stats
}
