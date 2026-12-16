use std::cell::RefCell;
use std::rc::Rc;

use crate::dom::NodePtr;

use super::super::capture::WindowCapture;
use super::super::node_create::create_js_node;
use super::super::registry::NodeRegistry;
use super::super::selectors::query;
use super::super::tree::mutation;
use super::callbacks::{
    add_event_listener, console_log, create_comment, create_element, create_text_node,
    dispatch_event_global, document_method, element_from_point, get_element_by_id,
    install_element_factories, match_media_query, noop_callback, observe_intersections,
    observe_resizes, viewport_scroll_to, viewport_view,
};
use super::custom_elements::{
    ce_construction_stack_top_native, ce_define_native, ce_get_native,
    ce_has_pending_connected_reaction_native, ce_is_defined_native, ce_state_native,
    ce_upgrade_candidates_native, ce_upgrade_now_native, ce_when_defined_native,
};
use super::encoding::{atob, btoa, structured_clone};
use super::fetch_bridge::{
    aurora_fetch_abort, aurora_fetch_poll, aurora_fetch_read, aurora_fetch_start, aurora_fetch_sync,
};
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
    super::super::dom_exception::install(scope);
    super::super::text_encoding::install(scope);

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
    document_method(scope, document_obj, "getElementById", get_element_by_id);
    document_method(scope, document_obj, "createElement", create_element);
    document_method(scope, document_obj, "createTextNode", create_text_node);
    document_method(scope, document_obj, "createComment", create_comment);
    document_method(scope, document_obj, "elementFromPoint", element_from_point);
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
    install_global_fn!("__aurora_ce_get_native", ce_get_native);
    install_global_fn!("__aurora_ce_when_defined_native", ce_when_defined_native);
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

    install_document_structure(scope, global, document_obj, document, registry);

    // Navigator stub.
    let navigator_template = v8::ObjectTemplate::new(scope);
    let navigator_obj = navigator_template
        .new_instance(scope)
        .expect("object template instantiation failed");
    navigator_obj.set(
        scope,
        v8_str(scope, "userAgent").into(),
        v8_str(scope, crate::fetch::http::USER_AGENT).into(),
    );
    global.set(
        scope,
        v8_str(scope, "navigator").into(),
        navigator_obj.into(),
    );

    super::super::location::install(scope, global, registry);
    super::super::history::install(scope, global);

    // Timer and rAF support.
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

    // Event listeners.
    let add_event_listener_js = v8::FunctionTemplate::new(scope, add_event_listener)
        .get_function(scope)
        .expect("function template yields a function outside of a pending exception");
    global.set(
        scope,
        v8_str(scope, "addEventListener").into(),
        add_event_listener_js.into(),
    );
    document_obj.set(
        scope,
        v8_str(scope, "addEventListener").into(),
        add_event_listener_js.into(),
    );

    let dispatch_event_js = v8::FunctionTemplate::new(scope, dispatch_event_global)
        .get_function(scope)
        .expect("function template yields a function outside of a pending exception");
    global.set(
        scope,
        v8_str(scope, "dispatchEvent").into(),
        dispatch_event_js.into(),
    );
    document_obj.set(
        scope,
        v8_str(scope, "dispatchEvent").into(),
        dispatch_event_js.into(),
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

fn install_document_structure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    document_obj: v8::Local<'s, v8::Object>,
    document: &NodePtr,
    registry: &Rc<NodeRegistry>,
) {
    // Set document structure fields
    let bodies = registry
        .collect_by_tag_dom("body", document)
        .unwrap_or_else(|| {
            let mut bodies = Vec::new();
            query::collect_by_tag(document, "body", &mut bodies);
            bodies
        });
    if let Some(body_node) = bodies.first() {
        let js_body = create_js_node(scope, body_node.clone(), registry, document);
        document_obj.set(scope, v8_str(scope, "body").into(), js_body.into());
    }

    let heads = registry
        .collect_by_tag_dom("head", document)
        .unwrap_or_else(|| {
            let mut heads = Vec::new();
            query::collect_by_tag(document, "head", &mut heads);
            heads
        });
    if let Some(head_node) = heads.first() {
        let js_head = create_js_node(scope, head_node.clone(), registry, document);
        document_obj.set(scope, v8_str(scope, "head").into(), js_head.into());
    }

    let htmls = registry
        .collect_by_tag_dom("html", document)
        .unwrap_or_else(|| {
            let mut htmls = Vec::new();
            query::collect_by_tag(document, "html", &mut htmls);
            htmls
        });
    if let Some(html_node) = htmls.first() {
        let js_html = create_js_node(scope, html_node.clone(), registry, document);
        document_obj.set(
            scope,
            v8_str(scope, "documentElement").into(),
            js_html.into(),
        );
    } else {
        let js_doc = create_js_node(scope, document.clone(), registry, document);
        document_obj.set(
            scope,
            v8_str(scope, "documentElement").into(),
            js_doc.into(),
        );
    }

    document_obj.set(scope, v8_str(scope, "defaultView").into(), global.into());

    // document.title
    let titles = registry
        .collect_by_tag_dom("title", document)
        .unwrap_or_else(|| {
            let mut titles = Vec::new();
            query::collect_by_tag(document, "title", &mut titles);
            titles
        });
    if let Some(title_node) = titles.first() {
        let text = mutation::collect_text(title_node);
        document_obj.set(
            scope,
            v8_str(scope, "title").into(),
            v8_str(scope, &text).into(),
        );
    }
}
