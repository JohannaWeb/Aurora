use std::cell::RefCell;
use std::rc::Rc;

use crate::dom::NodePtr;

use super::super::capture::WindowCapture;
use super::super::node_create::create_js_node;
use super::super::registry::NodeRegistry;
use super::callbacks::{
    console_log, install_element_factories, match_media_query, noop_callback,
    observe_intersections, observe_resizes, viewport_scroll_to, viewport_view,
};
use super::custom_elements::{
    ce_construction_stack_top_native, ce_define_native, ce_has_pending_connected_reaction_native,
    ce_is_defined_native, ce_state_native, ce_upgrade_candidates_native, ce_upgrade_now_native,
};
use super::encoding::{atob, btoa, structured_clone};
use super::fetch_bridge::{
    aurora_fetch_abort, aurora_fetch_poll, aurora_fetch_read, aurora_fetch_start, aurora_fetch_sync,
};
use super::script_errors;
use super::timers::{
    cancel_animation_frame, clear_timer, request_animation_frame, set_interval, set_timeout,
};
use super::v8_str;

pub(super) fn install_globals<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    document: &NodePtr,
    registry: &Rc<NodeRegistry>,
    window: &RefCell<WindowCapture>,
) {
    // window, self, globalThis aliases.
    global.set(scope, v8_str(scope, "window").into(), global.into());
    global.set(scope, v8_str(scope, "self").into(), global.into());
    super::super::bindings::install(scope, registry);
    super::super::create_event::install(scope, registry);
    super::super::dom_exception::install(scope);
    super::super::editing::install(scope);
    super::super::css::install(scope, registry);
    super::super::text_encoding::install(scope);
    super::super::web_url::install(scope);

    // Simple console.log implementation.
    let console_template = v8::ObjectTemplate::new(scope);
    let log_fn = v8::FunctionTemplate::new(scope, console_log);
    console_template.set(v8_str(scope, "log").into(), log_fn.into());
    console_template.set(v8_str(scope, "info").into(), log_fn.into());
    console_template.set(v8_str(scope, "warn").into(), log_fn.into());
    console_template.set(v8_str(scope, "error").into(), log_fn.into());

    let console_obj = console_template
        .new_instance(scope)
        .expect("object template instantiation failed");
    global.set(scope, v8_str(scope, "console").into(), console_obj.into());

    // The document node's one wrapper: the same object the registry
    // hands out for it (e.g. as `documentElement.parentNode`), with
    // the document-only entry points on top. Document members move to
    // generated bindings in P2.5.
    let document_obj = create_js_node(scope, document.clone(), registry, document);
    global.set(scope, v8_str(scope, "document").into(), document_obj.into());
    install_element_factories(scope, registry);

    // Native custom-element registry bindings.
    // Engine hooks go to the private object; web APIs onto the global.
    macro_rules! install_global_fn {
        ($js_name:literal, $callback:expr) => {
            if $js_name.starts_with("__aurora_") {
                super::super::internals::set_fn(scope, $js_name, $callback);
            } else {
                let function = v8::FunctionTemplate::new(scope, $callback)
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception");
                global.set(scope, v8_str(scope, $js_name).into(), function.into());
            }
        };
    }
    install_global_fn!("__aurora_ce_define_native", ce_define_native);
    install_global_fn!("__aurora_ce_is_defined_native", ce_is_defined_native);
    install_global_fn!(
        "__aurora_ce_upgrade_candidates_native",
        ce_upgrade_candidates_native
    );
    super::ce_interface::install(scope, global);
    install_global_fn!(
        "__aurora_ce_for_node_is_global__",
        super::scoped_elements::is_global_for_node
    );
    install_global_fn!(
        "__aurora_ce_create_with_registry__",
        super::scoped_elements::create_with_registry
    );
    install_global_fn!(
        "__aurora_ce_construction_stack_top_native",
        ce_construction_stack_top_native
    );
    install_global_fn!("__aurora_ce_state_native", ce_state_native);
    install_global_fn!("__aurora_ce_upgrade_now_native__", ce_upgrade_now_native);
    install_global_fn!(
        "__aurora_ce_has_pending_connected_reaction_native",
        ce_has_pending_connected_reaction_native
    );
    // When native CE reactions are on (the default; see
    // `NodeRegistry::native_ce_reactions`), the JS shim's upgrade path
    // defers connectedCallback to the native reaction queue when one is
    // pending (the trampoline drives it back through connectUpgraded).
    let native_reactions = v8::Boolean::new(scope, registry.native_ce_reactions.get());
    super::super::internals::set(
        scope,
        "__aurora_native_ce_reactions__",
        native_reactions.into(),
    );

    super::super::navigator::install(scope, global);
    if super::super::worker::is_worker(scope) {
        super::super::location::install_for_worker(scope, global);
    } else {
        super::super::location::install(scope, global, registry);
    }
    super::super::history::install(scope, global);

    // Timer and rAF support.
    operation(scope, global, "postMessage", 1, super::messages::post);
    operation(
        scope,
        global,
        "queueMicrotask",
        1,
        script_errors::queue_microtask,
    );
    operation(scope, global, "reportError", 1, script_errors::report_error);
    super::super::internals::set_fn(scope, "__aurora_report__", script_errors::report_error);
    super::super::internals::set_fn(scope, "__aurora_invoke__", script_errors::invoke);
    super::super::internals::set_fn(
        scope,
        "__aurora_invoke_listener__",
        script_errors::invoke_listener,
    );
    super::super::internals::set_fn(
        scope,
        "__aurora_invoke_handler__",
        script_errors::invoke_handler,
    );
    operation(scope, global, "setTimeout", 1, set_timeout);
    operation(scope, global, "setInterval", 1, set_interval);
    operation(scope, global, "clearTimeout", 0, clear_timer);
    operation(scope, global, "clearInterval", 0, clear_timer);
    operation(
        scope,
        global,
        "requestAnimationFrame",
        1,
        request_animation_frame,
    );
    operation(
        scope,
        global,
        "cancelAnimationFrame",
        1,
        cancel_animation_frame,
    );

    // Real MutationObserver (replaces the never-firing JS stub).
    super::super::mutation_observer::install(scope, global);

    // --- Browser APIs ---
    install_global_fn!("__aurora_fetch_sync__", aurora_fetch_sync);
    install_global_fn!("__aurora_fetch_start__", aurora_fetch_start);
    install_global_fn!("__aurora_fetch_poll__", aurora_fetch_poll);
    install_global_fn!("__aurora_fetch_read__", aurora_fetch_read);
    install_global_fn!("__aurora_fetch_abort__", aurora_fetch_abort);

    // Stubs and no-ops
    let noop = v8::FunctionTemplate::new(scope, noop_callback)
        .get_function(scope)
        .expect("function template yields a function outside of a pending exception");
    global.set(scope, v8_str(scope, "alert").into(), noop.into());

    // atob / btoa
    global.set(
        scope,
        v8_str(scope, "atob").into(),
        v8::FunctionTemplate::new(scope, atob)
            .get_function(scope)
            .expect("function template yields a function outside of a pending exception")
            .into(),
    );
    global.set(
        scope,
        v8_str(scope, "btoa").into(),
        v8::FunctionTemplate::new(scope, btoa)
            .get_function(scope)
            .expect("function template yields a function outside of a pending exception")
            .into(),
    );

    // structuredClone
    global.set(
        scope,
        v8_str(scope, "structuredClone").into(),
        v8::FunctionTemplate::new(scope, structured_clone)
            .get_function(scope)
            .expect("function template yields a function outside of a pending exception")
            .into(),
    );

    super::super::crypto::install(scope, global);
    super::super::css_namespace::install(scope, global);
    super::super::dom_implementation::install(scope, global);
    super::super::screen::install(scope, global);
    super::super::performance::install(scope, global, registry);

    install_global_fn!("__aurora_view__", viewport_view);
    install_global_fn!("__aurora_scroll_to__", viewport_scroll_to);
    install_global_fn!("__aurora_observe_resizes__", observe_resizes);
    install_global_fn!("__aurora_match_media__", match_media_query);
    install_global_fn!(
        "getComputedStyle",
        super::super::style_class::computed_style::get_computed_style
    );
    install_global_fn!("__aurora_observe_intersections__", observe_intersections);

    global.set(
        scope,
        v8_str(scope, "devicePixelRatio").into(),
        v8::Number::new(scope, 1.0).into(),
    );

    // Storage
    super::super::storage::install(
        scope,
        global,
        registry,
        window.borrow().storage.clone(),
        window.borrow().session.clone(),
    );

    // Web Streams (installed before Response/fetch)
    super::super::streams::install(scope);
}

fn operation(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<v8::Object>,
    name: &str,
    length: i32,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let function = v8::Function::builder(callback)
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .expect("window operation");
    let key = v8_str(scope, name);
    function.set_name(key);
    global.set(scope, key.into(), function.into());
}
