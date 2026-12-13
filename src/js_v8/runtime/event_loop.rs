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

            for entry in ready {
                let callback = v8::Local::new(scope, entry.callback);
                let _ = callback.call(scope, global.into(), &[]);

                if let Some(interval) = entry.interval {
                    self.window
                        .borrow_mut()
                        .timers
                        .push(super::super::capture::TimerEntry {
                            id: entry.id,
                            callback: v8::Global::new(scope, callback),
                            deadline: now + interval,
                            interval: Some(interval),
                        });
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
        let callbacks = std::mem::take(&mut self.window.borrow_mut().animation_frames);
        if callbacks.is_empty() {
            return false;
        }

        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        let context = v8::Local::new(scope, &self.context);
        let global = context.global(scope);
        let timestamp = now
            .duration_since(self.window.borrow().time_origin)
            .as_secs_f64()
            * 1000.0;
        let ts_val = v8::Number::new(scope, timestamp);

        for entry in callbacks {
            let callback = v8::Local::new(scope, entry.callback);
            let _ = callback.call(scope, global.into(), &[ts_val.into()]);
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
        self.window.borrow().timers.iter().map(|t| t.deadline).min()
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
