use std::time::Instant;

use crate::dom::NodePtr;

use super::super::node_create::create_js_node;
use super::{V8Runtime, exception_message};

impl V8Runtime {
    /// Snapshot due handles so each callback can still cancel a later one.
    pub(super) fn ready_timers(
        window: &std::cell::RefCell<super::WindowCapture>,
        now: Instant,
    ) -> Vec<(Instant, u32)> {
        let window = window.borrow();
        let mut ready: Vec<_> = window
            .timers
            .iter()
            .filter(|(_, t)| t.deadline <= now)
            .map(|(&id, t)| (t.deadline, id))
            .collect();
        ready.sort_unstable();
        ready.truncate(100);
        ready
    }

    pub(super) fn run_js_quiet(&mut self, source: &str) {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let _ = super::super::internals::run_script(scope, source);
    }

    /// Calls the `v8_post.js` UI-event hook `name` with `node`'s wrapper and
    /// `numbers`, then runs microtasks, as after any task that ran script.
    /// Returns whether the hook existed and ran.
    pub(super) fn call_ui_hook(&mut self, name: &str, node: &NodePtr, numbers: &[f64]) -> bool {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let global = scope.get_current_context().global(scope);
        let Some(hook) = super::super::internals::hook(scope, name) else {
            return false;
        };
        let wrapper = create_js_node(scope, node.clone(), &self.registry, &self.document);
        let mut args: Vec<v8::Local<v8::Value>> = vec![wrapper.into()];
        for n in numbers {
            args.push(v8::Number::new(scope, *n).into());
        }
        let ran = hook.call(scope, global.into(), &args).is_some();
        if !ran {
            log::warn!(target: "aurora::js", "{name}: {}", exception_message(scope, "threw"));
        }
        scope.perform_microtask_checkpoint();
        true
    }

    /// Rechecks IntersectionObserver targets if layout ran, the viewport
    /// scrolled or one was added since the last check. Like the rest of a
    /// rendering update, this waits for render-blocking stylesheets and works
    /// on up-to-date layout. Returns whether it laid out or notified any.
    pub(super) fn update_intersections(&mut self) -> bool {
        if !self.registry.observes_intersections.get() || self.registry.is_render_blocked() {
            return false;
        }
        // Counts as work: the caller has to repaint for it.
        let laid_out = crate::js_engine::EventLoopScheduler::perform_style_and_layout(self);
        let Some(generation) = self.registry.layout_generation() else {
            return laid_out;
        };
        let state = Some((generation, self.registry.scroll.get()));
        if self.registry.intersections_checked.replace(state) == state {
            return laid_out;
        }
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let global = scope.get_current_context().global(scope);
        let Some(hook) = super::super::internals::hook(scope, "__aurora_update_intersections__")
        else {
            return laid_out;
        };
        let notified = hook
            .call(scope, global.into(), &[])
            .is_some_and(|value| value.is_true());
        scope.perform_microtask_checkpoint();
        laid_out | notified
    }

    /// ResizeObserver's part of a rendering update: deliver observations
    /// whose size changed in rounds of increasing tree depth, laying out
    /// between rounds, then report an error for any left undelivered (they
    /// are delivered next frame). Runs when layout changed or a target was
    /// added. <https://drafts.csswg.org/resize-observer/#html-event-loop>
    pub(super) fn update_resize_observations(&mut self) -> bool {
        if !self.registry.observes_resizes.get() || self.registry.is_render_blocked() {
            return false;
        }
        let mut worked = crate::js_engine::EventLoopScheduler::perform_style_and_layout(self);
        let Some(generation) = self.registry.layout_generation() else {
            return worked;
        };
        if self.registry.resizes_checked.get() == Some(generation) {
            return worked;
        }
        // Depth increases every round, so the tree depth bounds the loop; the
        // cap only guards against a broken hook.
        let mut depth = -1.0;
        for _ in 0..256 {
            match self.call_number_hook("__aurora_broadcast_resize_observations__", depth) {
                Some(shallowest) if shallowest >= 0.0 => {
                    worked = true;
                    depth = shallowest;
                    crate::js_engine::EventLoopScheduler::perform_style_and_layout(self);
                }
                _ => break,
            }
        }
        let skipped =
            depth >= 0.0 && self.call_number_hook("__aurora_resize_loop__", depth) == Some(1.0);
        if skipped {
            self.report_text("ResizeObserver loop completed with undelivered notifications.");
        }
        let checked = if skipped {
            None
        } else {
            self.registry.layout_generation()
        };
        self.registry.resizes_checked.set(checked);
        worked
    }

    fn report_text(&mut self, text: &str) {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        super::script_errors::report_text(scope, text);
        scope.perform_microtask_checkpoint();
    }

    /// Calls a global hook with one number and returns its numeric result.
    fn call_number_hook(&mut self, name: &str, arg: f64) -> Option<f64> {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let global = scope.get_current_context().global(scope);
        let hook = super::super::internals::hook(scope, name)?;
        let arg = v8::Number::new(scope, arg).into();
        let result = hook.call(scope, global.into(), &[arg]);
        if result.is_none() {
            log::warn!(target: "aurora::js", "{name}: {}", exception_message(scope, "threw"));
        }
        let value = result.and_then(|value| value.number_value(scope));
        scope.perform_microtask_checkpoint();
        value
    }

    /// Fires `load` or `error` at images whose load finished.
    pub(super) fn deliver_image_events(&mut self) -> bool {
        let finished = super::super::image_load::take_finished(&self.registry);
        for (node, loaded) in &finished {
            self.call_ui_hook(
                "__aurora_fire_load_event__",
                node,
                &[f64::from(u8::from(*loaded))],
            );
        }
        self.settle_image_decodes() || !finished.is_empty()
    }

    /// Settles `img.decode()` promises whose image loaded or failed.
    fn settle_image_decodes(&mut self) -> bool {
        if !super::super::image_decode::has_settled(&self.registry) {
            return false;
        }
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        super::super::image_decode::settle(scope, &self.registry);
        scope.perform_microtask_checkpoint();
        true
    }

    /// Fires `load` or `error` at `<link rel="stylesheet">` elements whose fetch finished.
    pub(super) fn deliver_link_events(&mut self) -> bool {
        let finished = super::super::link_load::take_finished(&self.registry);
        for (node, loaded) in &finished {
            self.call_ui_hook(
                "__aurora_fire_load_event__",
                node,
                &[f64::from(u8::from(*loaded))],
            );
        }
        !finished.is_empty()
    }

    /// An inserted script's `src`, resolved against the document URL.
    fn inserted_script_url(&self, node: &NodePtr) -> Option<String> {
        let src = node.attribute("src")?;
        let base = super::super::location::url(&self.registry);
        base.join(&src).ok().map(String::from)
    }

    /// Runs the inserted scripts that are ready, each as `document.currentScript`,
    /// and fires `load` at it (even if it threw) or `error` if it did not load.
    pub(super) fn run_inserted_scripts(&mut self) -> bool {
        let ready = super::super::script_load::take_ready(&self.registry);
        for (node, source) in &ready {
            let loaded = match source {
                Ok(source) => {
                    *self.registry.current_script.borrow_mut() = Some(node.clone());
                    let url = self.inserted_script_url(node);
                    let result = match &url {
                        Some(url) => {
                            crate::js_engine::JsRuntime::execute_script_at(self, source, url)
                        }
                        None => crate::js_engine::JsRuntime::execute(self, source),
                    };
                    if let Err(error) = result {
                        log::warn!(target: "aurora::js", "inserted script threw: {error}");
                    }
                    self.registry.current_script.borrow_mut().take();
                    true
                }
                Err(error) => {
                    log::warn!(target: "aurora::net", "inserted script failed to load: {error}");
                    false
                }
            };
            self.call_ui_hook(
                "__aurora_fire_load_event__",
                node,
                &[f64::from(u8::from(loaded))],
            );
        }
        !ready.is_empty()
    }

    /// Fires `load` if it only waited for scripts that have run by now.
    pub(super) fn fire_due_load(&mut self) -> bool {
        let is_due = super::super::script_load::take_load_event(&self.registry);
        if is_due {
            crate::js_engine::JsRuntime::fire_load(self);
        }
        is_due
    }

    /// Fires `resize` at `window` and `visualViewport`, and `change` at any
    /// tracked `MediaQueryList` whose result flipped, when the viewport changed.
    pub(super) fn fire_resize_event(&mut self) -> bool {
        let Some(current) = self.registry.viewport_size() else {
            return false;
        };
        if self.registry.last_viewport.get() == Some(current) {
            return false;
        }
        self.registry.last_viewport.set(Some(current));
        if let Some(doc) = self.registry.render_document() {
            doc.borrow_mut().perform_layout();
        }
        self.run_js_quiet("__aurora.__aurora_fire_resize_event__();");
        true
    }

    /// Fires `scroll` at the document (it bubbles to the window) if the
    /// viewport scrolled since the last one, like HTML's "run the scroll steps".
    pub(super) fn fire_scroll_event(&mut self) -> bool {
        if !self.registry.scroll_event_pending.replace(false) {
            return false;
        }
        self.run_js_quiet("__aurora.__aurora_fire_scroll_event__();");
        true
    }

    /// Session history traversals and `hashchange` events (history.rs).
    pub(super) fn run_history_tasks(&mut self) -> bool {
        if !self.registry.history.borrow().has_tasks() {
            return false;
        }
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        let ran = super::super::history::run_tasks(scope, &self.registry);
        scope.perform_microtask_checkpoint();
        ran
    }

    pub(super) fn fire_lifecycle_event(&mut self, event_type: &str) {
        // Lifecycle listeners live on the JS `document`/`window` EventTargets, so
        // fire through the JS event model rather than the legacy id-0 registry.
        // These events are delivered to both globals for compatibility, but they
        // must not bubble from document to window and then be dispatched again.
        let source = format!(
            "(function(){{ try {{ \
             document.dispatchEvent(new Event({event_type:?}, {{ bubbles: false }})); \
             window.dispatchEvent(new Event({event_type:?}, {{ bubbles: false }})); \
             }} catch (err) {{}} }})();"
        );
        self.run_js_quiet(&source);
    }
}
