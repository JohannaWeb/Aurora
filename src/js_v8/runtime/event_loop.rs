use std::time::Instant;

use super::V8Runtime;

impl crate::js_engine::EventLoopScheduler for V8Runtime {
    fn tick(&mut self, now: Instant) -> bool {
        let delivered = self.run_history_tasks()
            | self.run_inserted_scripts()
            | self.deliver_image_events()
            | self.deliver_link_events()
            | self.fire_resize_event()
            | self.fire_scroll_event()
            | self.update_intersections()
            | self.update_resize_observations();
        let ready = self.ready_timers(now);
        if ready.is_empty() {
            return delivered;
        }

        {
            let _entered = self.entered();
            v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
            let context = v8::Local::new(scope, &self.context);
            let global = context.global(scope);

            for (_, id) in ready {
                v8::tc_scope!(let scope, scope);
                // Release the borrow before calling script. A running interval
                // stays in the map so clearTimeout/clearInterval can stop it.
                let (callback, args) = {
                    let mut window = self.window.borrow_mut();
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
                if callback.call(scope, global.into(), &args).is_none() {
                    log::warn!(target: "aurora::js", "timer: {}", super::exception_message(scope, "threw"));
                }
                if let Some(entry) = self.window.borrow_mut().timers.get_mut(&id)
                    && let Some(interval) = entry.interval
                {
                    entry.deadline = crate::clock::now().max(now) + interval;
                }
            }
        }

        true
    }

    fn deliver_mutation_records(&mut self) -> bool {
        // Custom-element reactions are microtasks too; drain them first since a
        // `connectedCallback` can mutate the DOM and queue MutationObserver
        // records that should be delivered in the same checkpoint.
        let reactions = self.drain_custom_element_reactions();
        if !super::super::mutation_observer::has_pending(&self.registry) {
            return reactions;
        }
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        super::super::mutation_observer::deliver(scope, &self.registry) || reactions
    }

    fn has_animation_frame_callbacks(&self) -> bool {
        !self.window.borrow().animation_frames.is_empty()
    }

    fn drain_animation_frame_callbacks(&mut self, now: Instant) -> bool {
        let handles: Vec<_> = self
            .window
            .borrow()
            .animation_frames
            .keys()
            .copied()
            .collect();
        if handles.is_empty() {
            return false;
        }

        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        let receiver = v8::undefined(scope);
        let timestamp = now
            .duration_since(self.window.borrow().time_origin)
            .as_secs_f64()
            * 1000.0;
        let ts_val = v8::Number::new(scope, timestamp);

        for id in handles {
            let Some(callback) = self.window.borrow_mut().animation_frames.remove(&id) else {
                continue;
            };
            v8::tc_scope!(let scope, scope);
            let callback = v8::Local::new(scope, callback);
            if callback
                .call(scope, receiver.into(), &[ts_val.into()])
                .is_none()
            {
                log::warn!(target: "aurora::js", "animation frame: {}", super::exception_message(scope, "threw"));
            }
        }

        true
    }

    fn perform_style_and_layout(&mut self) -> bool {
        if !self.registry.has_dirty_bits() {
            return false;
        }
        let Some(doc) = self.registry.render_document() else {
            return false;
        };
        if !self.registry.take_needs_reflow() {
            return false;
        }
        doc.borrow_mut().perform_layout()
    }

    fn take_needs_reflow(&mut self) -> bool {
        self.registry.take_needs_reflow()
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.window
            .borrow()
            .timers
            .values()
            .map(|t| t.deadline)
            .min()
    }

    fn has_pending_loads(&self) -> bool {
        super::super::image_load::has_pending(&self.registry)
            || super::super::link_load::has_pending(&self.registry)
            || super::super::script_load::has_pending(&self.registry)
            || super::super::media_source::has_pending_decodes(&self.registry)
    }

    fn has_active_media(&self) -> bool {
        super::super::media_source::has_active_players(&self.registry)
    }

    fn advance_media(&mut self, now: Instant) -> bool {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        super::super::media_source::advance_players(scope, &self.registry, now)
    }
}
