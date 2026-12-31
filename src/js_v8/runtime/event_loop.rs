use std::time::Instant;

use super::{V8Runtime, frame_scripts, frames, message_ports, messages};
use crate::js_v8::{animation_events, worker};

impl crate::js_engine::EventLoopScheduler for V8Runtime {
    fn run_tasks(&mut self, now: Instant, until: Option<Instant>) -> bool {
        let delivered = self.run_history_tasks()
            | self.run_inserted_scripts()
            | self.fire_due_load()
            | self.deliver_image_events()
            | self.deliver_link_events()
            | self.fire_resize_event()
            | self.fire_scroll_event()
            | self.update_intersections()
            | self.update_resize_observations();
        let mut active = delivered;
        let _entered = self.entered();
        active |= self.inbox.run(&mut self.isolate, &self.context, until);
        active |= messages::deliver(&mut self.isolate, &self.context, &self.window);
        active |= message_ports::deliver(&mut self.isolate, &self.context, &self.window);
        active |= Self::run_timers(&mut self.isolate, &self.context, &self.window, now, until);
        for frame in frames::descendants(&self.registry) {
            active |= frame_scripts::run(&mut self.isolate, &frame);
            if frames::has_pending_loads(&frame.registry) {
                v8::scope_with_context!(let scope, &mut self.isolate, &frame.context);
                active |= frames::deliver_load_events(scope, &frame.registry);
            }
            active |= messages::deliver(&mut self.isolate, &frame.context, &frame.window);
            active |= message_ports::deliver(&mut self.isolate, &frame.context, &frame.window);
            active |=
                Self::run_timers(&mut self.isolate, &frame.context, &frame.window, now, until);
        }
        if frames::has_pending_loads(&self.registry) {
            v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
            active |= frames::deliver_load_events(scope, &self.registry);
        }
        active
    }

    fn deliver_mutation_records(&mut self) -> bool {
        let mut delivered = self.drain_custom_element_reactions();
        if super::super::mutation_observer::has_pending(&self.registry) {
            let _entered = self.entered();
            v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
            delivered |= super::super::mutation_observer::deliver(scope, &self.registry);
        }
        for frame in frames::descendants(&self.registry) {
            let registry = &frame.registry;
            if registry.ce_registry.has_pending_reactions()
                || super::super::mutation_observer::has_pending(registry)
            {
                let _entered = self.entered();
                v8::scope_with_context!(let scope, &mut self.isolate, &frame.context);
                delivered |= super::super::custom_elements::drain_reactions(scope, registry);
                delivered |= super::super::mutation_observer::deliver(scope, registry);
            }
        }
        delivered
    }

    fn has_animation_frame_callbacks(&self) -> bool {
        !self.window.borrow().animation_frames.is_empty()
            || frames::descendants(&self.registry)
                .any(|frame| !frame.window.borrow().animation_frames.is_empty())
    }

    fn drain_animation_frame_callbacks(&mut self, now: Instant) -> bool {
        let _entered = self.entered();
        let mut active =
            Self::run_animation_frames(&mut self.isolate, &self.context, &self.window, now);
        for frame in frames::descendants(&self.registry) {
            active |=
                Self::run_animation_frames(&mut self.isolate, &frame.context, &frame.window, now);
        }
        active
    }

    fn advance_animations(&mut self, now: Instant) -> bool {
        let Some(document) = self.registry.render_document() else {
            return false;
        };
        let animating = document.borrow_mut().begin_frame(now);
        let events = document.borrow_mut().take_animation_events();
        if !events.is_empty() {
            let _entered = self.entered();
            v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
            for event in &events {
                animation_events::fire(scope, &self.registry, event);
            }
        }
        animating
    }

    fn is_animating(&self) -> bool {
        self.registry
            .render_document()
            .is_some_and(|document| document.borrow().is_animating())
    }

    fn perform_style_and_layout(&mut self) -> bool {
        let Some(doc) = self.registry.render_document() else {
            return false;
        };
        let mut doc = doc.borrow_mut();
        let was_changed = self.registry.take_needs_reflow() || doc.is_animating();
        // Script may have read a size since, which laid the page out already,
        // or have changed only what isn't in the document.
        was_changed && doc.needs_repaint() && doc.perform_layout()
    }

    fn take_needs_reflow(&mut self) -> bool {
        self.registry.take_needs_reflow()
    }

    fn next_deadline(&self) -> Option<Instant> {
        if self.inbox.has_ready() {
            return Some(crate::clock::now());
        }
        let next = |window: &std::cell::RefCell<super::WindowCapture>| {
            let window = window.borrow();
            if !window.messages.is_empty() || window.port_messages.has_ready() {
                return Some(crate::clock::now());
            }
            window.timers.values().map(|t| t.deadline).min()
        };
        next(&self.window)
            .into_iter()
            .chain(frames::descendants(&self.registry).filter_map(|f| next(&f.window)))
            .min()
    }

    fn has_pending_loads(&self) -> bool {
        frames::has_pending_loads(&self.registry)
            || frames::descendants(&self.registry).any(|frame| {
                frames::has_pending_loads(&frame.registry)
                    || super::super::script_load::has_pending(&frame.registry)
            })
            || super::super::image_load::has_pending(&self.registry)
            || super::super::link_load::has_pending(&self.registry)
            || super::super::script_load::has_pending(&self.registry)
            || super::super::media_source::has_pending_decodes(&self.registry)
    }

    fn has_busy_workers(&self) -> bool {
        worker::has_busy(&self.registry)
            || frames::descendants(&self.registry).any(|frame| worker::has_busy(&frame.registry))
    }

    fn has_active_media(&self) -> bool {
        super::super::media_source::has_active_players(&self.registry)
    }

    fn next_media_deadline(&self, now: Instant) -> Option<Instant> {
        super::super::media_source::next_advance(&self.registry, now)
    }

    fn advance_media(&mut self, now: Instant) -> bool {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        super::super::media_source::advance_players(scope, &self.registry, now)
    }
}

impl V8Runtime {
    /// One turn of a worker's event loop. It has no document, so there is
    /// nothing to load or lay out.
    pub(in crate::js_v8) fn run_worker_tasks(&mut self) {
        let _entered = self.entered();
        self.inbox.run(&mut self.isolate, &self.context, None);
        message_ports::deliver(&mut self.isolate, &self.context, &self.window);
        let now = crate::clock::now();
        Self::run_timers(&mut self.isolate, &self.context, &self.window, now, None);
    }

    fn run_timers(
        isolate: &mut v8::OwnedIsolate,
        context: &v8::Global<v8::Context>,
        window: &std::cell::RefCell<super::WindowCapture>,
        now: Instant,
        until: Option<Instant>,
    ) -> bool {
        let ready = Self::ready_timers(window, now);
        if ready.is_empty() {
            return false;
        }

        {
            v8::scope_with_context!(let scope, &mut *isolate, context);
            let context = v8::Local::new(scope, context);
            let global = context.global(scope);

            for (_, id) in ready {
                // Release the borrow before calling script. A running interval
                // stays in the map so clearTimeout/clearInterval can stop it.
                let (callback, args) = {
                    let mut window = window.borrow_mut();
                    let Some(entry) = window.timers.get(&id) else {
                        continue;
                    };
                    let callback = v8::Local::new(scope, &entry.callback);
                    let args: Vec<_> = entry
                        .arguments
                        .iter()
                        .map(|arg| v8::Local::new(scope, arg))
                        .collect();
                    if entry.interval.is_none() {
                        window.timers.remove(&id);
                    }
                    (callback, args)
                };
                super::script_errors::call(scope, callback, global.into(), &args);
                if let Some(entry) = window.borrow_mut().timers.get_mut(&id)
                    && let Some(interval) = entry.interval
                {
                    entry.deadline = crate::clock::now().max(now) + interval;
                }
                // The others stay due, and run first in the next turn.
                if until.is_some_and(|until| crate::clock::now() >= until) {
                    break;
                }
            }
        }

        true
    }

    fn run_animation_frames(
        isolate: &mut v8::OwnedIsolate,
        context: &v8::Global<v8::Context>,
        window: &std::cell::RefCell<super::WindowCapture>,
        now: Instant,
    ) -> bool {
        let handles: Vec<_> = window.borrow().animation_frames.keys().copied().collect();
        if handles.is_empty() {
            return false;
        }

        v8::scope_with_context!(let scope, &mut *isolate, context);
        let receiver = v8::undefined(scope);
        let timestamp = now
            .duration_since(window.borrow().time_origin)
            .as_secs_f64()
            * 1000.0;
        let ts_val = v8::Number::new(scope, timestamp);

        for id in handles {
            let Some(callback) = window.borrow_mut().animation_frames.remove(&id) else {
                continue;
            };
            let callback = v8::Local::new(scope, callback);
            super::script_errors::call(scope, callback, receiver.into(), &[ts_val.into()]);
        }

        true
    }
}
