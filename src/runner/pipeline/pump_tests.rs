use super::pump::{PumpClock, drain_ready_work_with_clock, pump_ready_work_with_clock};
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;
use crate::runner::event_loop::{EventLoopPhase, FRAME_INTERVAL};
use std::time::{Duration, Instant};

struct FakeClock {
    now: Instant,
    standing: bool,
    sleeps: Vec<Duration>,
    io_waits: usize,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            now: Instant::now(),
            standing: false,
            sleeps: Vec::new(),
            io_waits: 0,
        }
    }
}

impl PumpClock for FakeClock {
    fn now(&self) -> Instant {
        self.now
    }

    fn sleep(&mut self, duration: Duration) {
        self.sleeps.push(duration);
        self.now += duration;
    }

    fn is_standing(&self) -> bool {
        self.standing
    }

    fn wait_for_background_io(&mut self) {
        self.io_waits += 1;
    }
}

/// Minimal mock runtime for deterministic phase-count and fake-clock testing.
struct MockRuntime {
    timer_at: Option<Instant>,
    timer_schedules_raf: bool,
    raf_queue: Vec<u32>,
    raf_reschedules: u32,
    pending_load_until: Option<Instant>,
    load_delivered: bool,
    busy_zero_timers: bool,
    events: Vec<(String, Duration)>,
    origin: Instant,
}

impl MockRuntime {
    fn idle(origin: Instant) -> Self {
        Self {
            timer_at: None,
            timer_schedules_raf: false,
            raf_queue: Vec::new(),
            raf_reschedules: 0,
            pending_load_until: None,
            load_delivered: false,
            busy_zero_timers: false,
            events: Vec::new(),
            origin,
        }
    }
}

impl EventLoopScheduler for MockRuntime {
    fn run_tasks(&mut self, now: Instant, _until: Option<Instant>) -> bool {
        if self.busy_zero_timers {
            self.timer_at = Some(now);
            return true;
        }
        let mut did_work = false;
        if let Some(until) = self.pending_load_until
            && now >= until
        {
            self.pending_load_until = None;
            self.load_delivered = true;
            self.events
                .push(("load".into(), now.duration_since(self.origin)));
            did_work = true;
        }
        if let Some(deadline) = self.timer_at
            && now >= deadline
        {
            self.timer_at = None;
            self.events
                .push(("timer".into(), now.duration_since(self.origin)));
            if self.timer_schedules_raf {
                self.raf_queue.push(1);
            }
            did_work = true;
        }
        did_work
    }

    fn deliver_mutation_records(&mut self) -> bool {
        false
    }

    fn has_animation_frame_callbacks(&self) -> bool {
        !self.raf_queue.is_empty()
    }

    fn drain_animation_frame_callbacks(&mut self, now: Instant) -> bool {
        let batch = std::mem::take(&mut self.raf_queue);
        if batch.is_empty() {
            return false;
        }
        for id in batch {
            self.events
                .push((format!("raf:{id}"), now.duration_since(self.origin)));
            if self.raf_reschedules > 0 {
                self.raf_reschedules -= 1;
                self.raf_queue.push(id + 1);
            }
        }
        true
    }

    fn perform_style_and_layout(&mut self) -> bool {
        false
    }

    fn take_needs_reflow(&mut self) -> bool {
        false
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.timer_at
    }

    fn has_pending_loads(&self) -> bool {
        self.pending_load_until.is_some()
    }

    fn has_active_media(&self) -> bool {
        false
    }

    fn next_media_deadline(&self, _now: Instant) -> Option<Instant> {
        None
    }

    fn advance_media(&mut self, _now: Instant) -> bool {
        false
    }
}

#[test]
fn idle_runtime_exits_immediately_without_spending_budget() {
    let mut clock = FakeClock::new();
    let mut runtime = MockRuntime::idle(clock.now);

    let stats = pump_ready_work_with_clock(
        &mut runtime,
        false,
        Duration::from_millis(500),
        Duration::from_millis(500),
        &mut clock,
    );

    assert_eq!(stats.turns, 1);
    assert!(stats.fired_phases.is_empty());
    assert_eq!(stats.elapsed, Duration::ZERO);
    assert!(clock.sleeps.is_empty());
}

#[test]
fn real_v8_idle_document_stops_in_one_turn_with_zero_elapsed_time() {
    let dom = Parser::new("<!doctype html><body>idle</body>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    runtime.execute("void 0").unwrap();
    let mut clock = FakeClock::new();

    let stats = pump_ready_work_with_clock(
        &mut runtime,
        false,
        Duration::from_millis(500),
        Duration::from_millis(500),
        &mut clock,
    );

    assert_eq!(stats.turns, 1);
    assert!(stats.fired_phases.is_empty());
    assert_eq!(stats.elapsed, Duration::ZERO);
    assert!(clock.sleeps.is_empty());
}

#[test]
fn timer_scheduling_raf_runs_before_raf_and_nested_raf_waits_for_next_frame() {
    let mut clock = FakeClock::new();
    let mut runtime = MockRuntime::idle(clock.now);
    runtime.timer_at = Some(clock.now + Duration::from_millis(5));
    runtime.timer_schedules_raf = true;
    runtime.raf_reschedules = 1;

    let stats = pump_ready_work_with_clock(
        &mut runtime,
        false,
        Duration::from_millis(500),
        Duration::from_millis(500),
        &mut clock,
    );

    assert_eq!(
        runtime.events,
        vec![
            ("timer".into(), Duration::from_millis(5)),
            ("raf:1".into(), Duration::from_millis(5)),
            ("raf:2".into(), Duration::from_millis(5) + FRAME_INTERVAL),
        ]
    );
    assert_eq!(
        stats.fired_phases,
        vec![
            EventLoopPhase::RunTask,
            EventLoopPhase::RequestAnimationFrame,
            EventLoopPhase::RequestAnimationFrame,
        ]
    );
    // Exited promptly after the second frame rather than spending the 500ms budget.
    assert!(stats.elapsed < Duration::from_millis(30));
}

#[test]
fn real_v8_timer_schedules_raf_and_nested_raf_waits_for_next_frame() {
    let dom = Parser::new("<!doctype html><body>test</body>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    runtime
        .execute(
            r#"
            globalThis.log = [];
            setTimeout(() => {
                log.push('timer');
                requestAnimationFrame((t1) => {
                    log.push('raf1');
                    globalThis.t1 = t1;
                    requestAnimationFrame((t2) => {
                        log.push('raf2');
                        globalThis.t2 = t2;
                    });
                });
            }, 0);
            "#,
        )
        .unwrap();

    // Start the fake clock after `execute` so `clock.now` is >= V8's
    // `time_origin` and the 0ms timer deadline.
    let mut clock = FakeClock::new();
    let stats = pump_ready_work_with_clock(
        &mut runtime,
        false,
        Duration::from_millis(500),
        Duration::from_millis(500),
        &mut clock,
    );

    assert_eq!(
        runtime.eval_to_string("log.join('|')"),
        Ok("timer|raf1|raf2".into())
    );
    assert_eq!(
        runtime.eval_to_string("Math.round(t2 - t1) >= 16"),
        Ok("true".into())
    );
    assert!(stats.elapsed >= FRAME_INTERVAL);
    assert!(stats.elapsed < Duration::from_millis(40));
}

#[test]
fn pending_loads_keep_pump_alive_until_delivery_then_exit_promptly() {
    let mut clock = FakeClock::new();
    let mut runtime = MockRuntime::idle(clock.now);
    runtime.pending_load_until = Some(clock.now + Duration::from_millis(12));

    let stats = pump_ready_work_with_clock(
        &mut runtime,
        false,
        Duration::from_millis(500),
        Duration::from_millis(500),
        &mut clock,
    );

    assert!(runtime.load_delivered);
    assert_eq!(
        runtime.events,
        vec![("load".into(), Duration::from_millis(12))]
    );
    assert_eq!(stats.elapsed, Duration::from_millis(12));
}

#[test]
fn busy_timer_chain_is_bounded_by_budget() {
    let mut clock = FakeClock::new();
    clock.standing = true;
    let mut runtime = MockRuntime::idle(clock.now);
    runtime.busy_zero_timers = true;

    let stats = pump_ready_work_with_clock(
        &mut runtime,
        false,
        Duration::from_millis(20),
        Duration::from_millis(20),
        &mut clock,
    );

    assert_eq!(stats.elapsed, Duration::from_millis(20));
    assert_eq!(stats.turns, 20);
}

#[test]
fn drain_runs_due_work_without_waiting_for_later_timers_or_loads() {
    let mut clock = FakeClock::new();
    let mut runtime = MockRuntime::idle(clock.now);
    runtime.timer_at = Some(clock.now);
    runtime.timer_schedules_raf = true;

    let stats = drain_ready_work_with_clock(&mut runtime, &mut clock);
    assert_eq!(runtime.events.first().map(|e| e.0.as_str()), Some("timer"));
    assert!(stats.fired_phases.contains(&EventLoopPhase::RunTask));

    runtime.events.clear();
    runtime.timer_at = Some(clock.now + Duration::from_millis(500));
    runtime.pending_load_until = Some(clock.now + Duration::from_millis(200));
    let stats = drain_ready_work_with_clock(&mut runtime, &mut clock);
    assert!(runtime.events.is_empty());
    assert_eq!(stats.turns, 1);
    assert!(clock.sleeps.is_empty());
    assert_eq!(stats.elapsed, Duration::ZERO);
}

#[test]
fn drain_stops_a_zero_delay_timer_chain_within_its_budget() {
    let mut clock = FakeClock::new();
    clock.standing = true;
    let mut runtime = MockRuntime::idle(clock.now);
    runtime.busy_zero_timers = true;

    let stats = drain_ready_work_with_clock(&mut runtime, &mut clock);
    assert!(stats.elapsed <= Duration::from_millis(50));
    assert!(stats.turns >= 50);
}
