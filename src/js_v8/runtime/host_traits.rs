use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use crate::css::Stylesheet;
use crate::dom::NodePtr;
use crate::layout::{LayoutTree, ViewportSize};
use crate::render::SnapshotRebuildReason;

use super::super::navigator::{media_devices, user_activation};
use super::super::node_create::create_js_node;
use super::{V8Runtime, compile_and_run, compile_and_run_at, exception_message, v8_str};

impl crate::js_engine::InputDispatcher for V8Runtime {
    #[cfg(test)]
    fn dispatch_click(&mut self, node: &NodePtr, client_x: f32, client_y: f32) -> bool {
        self.call_ui_hook(
            "__aurora_dispatch_click__",
            node,
            &[client_x as f64, client_y as f64],
        )
    }

    fn dispatch_mouse_down(
        &mut self,
        node: &NodePtr,
        client_x: f32,
        client_y: f32,
        modifiers: u32,
    ) -> bool {
        user_activation::notify(&self.registry);
        self.call_ui_hook(
            "__aurora_dispatch_mouse_down__",
            node,
            &[client_x as f64, client_y as f64, modifiers as f64],
        )
    }

    fn dispatch_mouse_up_and_click(
        &mut self,
        release_node: &NodePtr,
        click_node: Option<&NodePtr>,
        client_x: f32,
        client_y: f32,
        modifiers: u32,
    ) -> bool {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let global = scope.get_current_context().global(scope);
        let Some(hook) = super::super::internals::hook(scope, "__aurora_dispatch_mouse_up__")
        else {
            return false;
        };
        let release_js =
            create_js_node(scope, release_node.clone(), &self.registry, &self.document);
        let click_js: v8::Local<v8::Value> = match click_node {
            Some(node) => {
                create_js_node(scope, node.clone(), &self.registry, &self.document).into()
            }
            None => v8::null(scope).into(),
        };
        let args: [v8::Local<v8::Value>; 5] = [
            release_js.into(),
            click_js,
            v8::Number::new(scope, client_x as f64).into(),
            v8::Number::new(scope, client_y as f64).into(),
            v8::Number::new(scope, modifiers as f64).into(),
        ];
        if hook.call(scope, global.into(), &args).is_none() {
            log::warn!(target: "aurora::js", "__aurora_dispatch_mouse_up__: {}", exception_message(scope, "threw"));
        }
        scope.perform_microtask_checkpoint();
        true
    }

    fn dispatch_pointer_move(
        &mut self,
        from: Option<&NodePtr>,
        to: Option<&NodePtr>,
        client_x: f32,
        client_y: f32,
        modifiers: u32,
    ) -> bool {
        self.move_pointer(from, to, (client_x, client_y), modifiers)
    }

    fn dispatch_key(&mut self, key: &crate::js_engine::KeyInput) -> crate::js_engine::KeyOutcome {
        // Escape is how users get out of things, not into them.
        if !key.released && key.key != "Escape" {
            user_activation::notify(&self.registry);
        }
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let global = scope.get_current_context().global(scope);
        let Some(hook) = super::super::internals::hook(scope, "__aurora_dispatch_key__") else {
            return crate::js_engine::KeyOutcome::default();
        };
        let modifiers = (key.shift as u32)
            | (key.ctrl as u32) << 1
            | (key.alt as u32) << 2
            | (key.meta as u32) << 3;
        let text: v8::Local<v8::Value> = match &key.text {
            Some(text) => v8_str(scope, text).into(),
            None => v8::null(scope).into(),
        };
        let args: [v8::Local<v8::Value>; 6] = [
            v8_str(scope, &key.key).into(),
            v8_str(scope, &key.code).into(),
            v8::Number::new(scope, key.key_code as f64).into(),
            text,
            v8::Number::new(scope, modifiers as f64).into(),
            v8::Boolean::new(scope, key.released).into(),
        ];
        let flags = match hook.call(scope, global.into(), &args) {
            Some(result) => result.uint32_value(scope).unwrap_or(0),
            None => {
                log::warn!(target: "aurora::js", "__aurora_dispatch_key__: {}", exception_message(scope, "threw"));
                0
            }
        };
        scope.perform_microtask_checkpoint();
        crate::js_engine::KeyOutcome {
            default_prevented: flags & 1 != 0,
            editable_target: flags & 2 != 0,
        }
    }
}

impl crate::js_engine::NavigationHost for V8Runtime {
    fn take_pending_navigation(&mut self) -> Option<String> {
        self.registry.pending_navigation.borrow_mut().take()
    }

    fn document_url(&self) -> Option<String> {
        let url = super::super::location::url(&self.registry);
        (url.as_str() != "about:blank").then(|| url.into())
    }

    fn take_pending_traversal(&mut self) -> Option<i32> {
        self.registry.history.borrow_mut().take_pending_traversal()
    }

    fn session_history_position(&mut self) -> Option<(String, usize)> {
        let url = super::super::location::url(&self.registry).to_string();
        Some((url, self.registry.history.borrow().after()))
    }

    fn set_session_history_around(&mut self, before: usize, after: usize) {
        self.registry.history.borrow_mut().set_around(before, after);
    }

    fn history_go(&mut self, delta: i32) -> bool {
        super::super::history::traverse_by(&self.registry, delta);
        true
    }

    fn set_document_url(&mut self, url: &str) {
        if let Ok(url) = url::Url::parse(url) {
            super::super::history::set_current_url(&self.registry, url);
            let _entered = self.entered();
            v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
            media_devices::expose_if_secure(scope);
        }
    }
}

impl crate::js_engine::JsRuntime for V8Runtime {
    fn execute(&mut self, script: &str) -> Result<(), String> {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        compile_and_run(scope, script).map(|_| ())
    }

    fn execute_script_at(&mut self, script: &str, url: &str) -> Result<(), String> {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        compile_and_run_at(scope, script, Some(url)).map(|_| ())
    }

    /// The parser runs each of its scripts as `document.currentScript`, the
    /// same slot `run_inserted_scripts` sets for inserted ones.
    fn set_current_script(&mut self, script: Option<&NodePtr>) {
        if let Some(script) = script {
            super::parser_frames::reached(&self.registry, script);
        }
        *self.registry.current_script.borrow_mut() = script.cloned();
    }

    fn set_shared_state(
        &mut self,
        layout_tree: Rc<RefCell<LayoutTree>>,
        stylesheet: Rc<RefCell<Stylesheet>>,
        viewport: Rc<RefCell<ViewportSize>>,
    ) {
        self.registry
            .set_shared_state(layout_tree, stylesheet, viewport, self.document.clone());
    }

    fn set_render_document(
        &mut self,
        render_document: Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>,
    ) {
        self.registry.set_render_document(render_document);
    }

    fn clear_dirty_bits(&mut self) {
        self.registry.clear_dirty_bits();
    }

    fn has_dirty_bits(&self) -> bool {
        self.registry.has_dirty_bits()
    }

    fn take_snapshot_rebuild_reason(&mut self) -> Option<SnapshotRebuildReason> {
        self.registry.take_snapshot_rebuild_reason()
    }

    fn set_system_focus(&mut self, focused: bool) {
        if self.registry.system_focus.replace(focused) == focused {
            return;
        }
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        super::super::dom_impl::fire_system_focus(scope, &self.registry, focused);
        scope.perform_microtask_checkpoint();
    }

    fn set_scroll_position(&mut self, x: f64, y: f64) {
        // A scroll from page script wins until the window has taken it.
        if self.registry.scroll_requested.get() || self.registry.scroll.get() == (x, y) {
            return;
        }
        self.registry.set_scroll((x, y));
        self.registry.scroll_event_pending.set(true);
    }

    fn take_scroll_request(&mut self) -> Option<(f64, f64)> {
        self.registry
            .scroll_requested
            .replace(false)
            .then(|| self.registry.scroll.get())
    }

    fn take_fullscreen_request(&mut self) -> Option<bool> {
        self.registry.pending_fullscreen.take()
    }

    fn exit_fullscreen(&mut self) {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let global = scope.get_current_context().global(scope);
        if let Some(func) =
            super::super::internals::hook(scope, "__aurora_exit_fullscreen_from_window__")
        {
            let _ = func.call(scope, global.into(), &[]);
            scope.perform_microtask_checkpoint();
        }
    }

    fn trigger_media_action(&mut self, action: &str) -> bool {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let global = scope.get_current_context().global(scope);
        let Some(func) = super::super::internals::hook(scope, "__aurora_trigger_media_action__")
        else {
            return false;
        };
        let arg = v8_str(scope, action);
        let res = func.call(scope, global.into(), &[arg.into()]);
        scope.perform_microtask_checkpoint();
        res.is_some_and(|v| v.boolean_value(scope))
    }

    fn fire_dom_content_loaded(&mut self) {
        {
            let _entered = self.entered();
            v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
            super::parser_frames::finished(&self.registry);
            super::frames::activate_pending(scope, &self.registry);
        }
        self.registry.ready_state.set("interactive");
        if let Some(document) = self.registry.document.borrow().clone() {
            super::super::media_element::inserted(&self.registry, &[document]);
        }
        self.fire_lifecycle_event("DOMContentLoaded");
    }

    fn fire_load(&mut self) {
        self.registry.ready_state.set("complete");
        self.fire_lifecycle_event("load");
    }

    fn has_ready_work(&self, now: Instant) -> bool {
        use crate::js_engine::EventLoopScheduler;
        self.has_animation_frame_callbacks()
            || super::super::mutation_observer::has_pending(&self.registry)
            || super::super::image_load::has_finished(&self.registry)
            || super::super::link_load::has_finished(&self.registry)
            || super::super::script_load::has_ready(&self.registry)
            || self.registry.history.borrow().has_tasks()
            || self.next_deadline().map(|d| d <= now).unwrap_or(false)
    }
}
