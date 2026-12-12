use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Once;
use std::time::{Duration, Instant};

use crate::css::Stylesheet;
use crate::dom::{Node, NodePtr};
use crate::layout::{LayoutTree, ViewportSize};
use crate::window::SnapshotRebuildReason;

use super::capture::WindowCapture;
use super::node_create::create_js_node;
use super::registry::NodeRegistry;
use super::selectors::query;
use super::tree::mutation;

// V8 allows exactly one platform per process, initialized before the first
// isolate and never torn down. V8 tolerates the platform living for the process.
static V8_INIT: Once = Once::new();

fn ensure_platform() {
    V8_INIT.call_once(|| {
        if let Some(flags) = super::determinism::v8_flags() {
            v8::V8::set_flags_from_string(&flags);
        }
        let platform = v8::new_default_platform(0, false).make_shared();
        v8::V8::initialize_platform(platform);
        v8::V8::initialize();
    });
}

pub(crate) struct V8Runtime {
    isolate: v8::OwnedIsolate,
    context: v8::Global<v8::Context>,
    window: Rc<RefCell<WindowCapture>>,
    _network_tasks: Rc<RefCell<NetworkTasks>>,
    pub(super) registry: Rc<NodeRegistry>,
    document: NodePtr,
}

/// RAII entry into this runtime's isolate.
///
/// `v8::OwnedIsolate` enters its isolate on creation and requires it to be the
/// thread's *current* isolate when dropped, which forces strict
/// reverse-creation drop order if isolates simply stay entered forever — a
/// non-starter for multiple tabs, each owning a runtime, closed in arbitrary
/// order. Instead, `V8Runtime` exits its isolate at the end of construction and
/// re-enters it only for the duration of each V8-touching operation via this
/// guard (V8 explicitly permits re-entering the current isolate, so nested
/// guarded calls are fine). `V8Runtime::drop` enters one final time so the
/// `OwnedIsolate` drop assertion holds no matter when the runtime is dropped.
struct EnteredIsolate {
    isolate: *const v8::Isolate,
}

impl Drop for EnteredIsolate {
    fn drop(&mut self) {
        // Safety: the guard never outlives the borrow of the V8Runtime that
        // created it, so the isolate is alive; enter/exit calls are balanced.
        unsafe { (*self.isolate).exit() };
    }
}

type NetworkTaskResult = Result<crate::fetch::http::HttpResponse, String>;

struct NetworkTasks {
    next_id: u32,
    tasks: HashMap<u32, crate::fetch::http::StreamingRequest>,
    registry: Rc<NodeRegistry>,
}

impl NetworkTasks {
    fn new(registry: Rc<NodeRegistry>) -> Self {
        Self {
            next_id: 1,
            tasks: HashMap::new(),
            registry,
        }
    }

    fn document_url(&self) -> Option<String> {
        let url = self.registry.url.borrow();
        matches!(url.scheme(), "http" | "https").then(|| url.as_str().to_string())
    }

    fn start(
        &mut self,
        url: String,
        method: String,
        body: Option<Vec<u8>>,
        headers: Vec<(String, String)>,
    ) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        if youtube_network_debug_enabled() {
            log::info!(
                target: "aurora::net",
                "[NET] JS async#{id} {method} {url} body={}B headers={}",
                body.as_ref().map_or(0, Vec::len),
                headers.len()
            );
        }
        let doc_url = self.document_url();
        let capabilities = self.registry.capabilities.borrow().clone();
        let stream = crate::fetch::http::start_streaming_request_with_capabilities(
            url,
            method,
            body,
            headers,
            doc_url,
            capabilities,
        );
        self.tasks.insert(id, stream);
        id
    }

    fn poll(&mut self, id: u32) -> Option<crate::fetch::http::PollHead> {
        let head = self.tasks.get_mut(&id)?.try_poll_head()?;
        if matches!(head, crate::fetch::http::PollHead::Complete(_)) {
            self.tasks.remove(&id);
        }
        Some(head)
    }

    fn read_chunk(&mut self, id: u32) -> Option<crate::fetch::http::StreamChunk> {
        let chunk = self.tasks.get_mut(&id)?.try_read_chunk()?;
        if matches!(
            chunk,
            crate::fetch::http::StreamChunk::Done | crate::fetch::http::StreamChunk::Error(_)
        ) {
            self.tasks.remove(&id);
        }
        Some(chunk)
    }

    fn abort(&mut self, id: u32) {
        self.tasks.remove(&id);
    }
}

fn youtube_network_debug_enabled() -> bool {
    matches!(
        std::env::var("AURORA_DEBUG_YOUTUBE").as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
    )
}

struct DocumentData {
    document: NodePtr,
    registry: Rc<NodeRegistry>,
}

impl V8Runtime {
    #[allow(dead_code)]
    pub(crate) fn new(document: NodePtr) -> Self {
        Self::with_render_document(document, None)
    }

    pub(crate) fn with_render_document(
        document: NodePtr,
        render_document: Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>,
    ) -> Self {
        Self::with_capabilities(document, render_document, crate::identity::Capabilities::all())
    }

    pub(crate) fn with_capabilities(
        document: NodePtr,
        render_document: Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>,
        capabilities: crate::identity::Capabilities,
    ) -> Self {
        ensure_platform();
        // Establish the parent back-pointer invariant for the initial tree so
        // connectivity/ancestor queries are O(depth); the parent pointer is then
        // treated as authoritative (see `selectors::query::find_parent`).
        crate::dom::reparent_subtree(&document);
        let mut isolate = v8::Isolate::new(v8::CreateParams::default());
        let window = Rc::new(RefCell::new(WindowCapture::new()));
        let registry = Rc::new(NodeRegistry::new());
        *registry.capabilities.borrow_mut() = capabilities;
        let network_tasks = Rc::new(RefCell::new(NetworkTasks::new(registry.clone())));
        // Make the document reachable from the registry (used by e.g.
        // MutationObserver record construction, which only has the registry).
        *registry.document.borrow_mut() = Some(document.clone());
        registry.set_render_document(render_document);

        let context = {
            v8::scope!(let scope, &mut isolate);

            // Create a global template and bind some basic globals.
            let global_template = v8::ObjectTemplate::new(scope);

            let context = v8::Context::new(
                scope,
                v8::ContextOptions {
                    global_template: Some(global_template),
                    ..Default::default()
                },
            );
            let scope = &mut v8::ContextScope::new(scope, context);

            let global = context.global(scope);

            // window, self, globalThis aliases.
            global.set(scope, v8_str(scope, "window").into(), global.into());
            global.set(scope, v8_str(scope, "self").into(), global.into());
            super::bindings::install(scope, &registry);
            super::dom_exception::install(scope);
            super::text_encoding::install(scope);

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

            // Document.
            let doc_data = Box::into_raw(Box::new(DocumentData {
                document: document.clone(),
                registry: registry.clone(),
            })) as *mut _;
            let doc_external = v8::External::new(scope, doc_data);

            // The document node's one wrapper: the same object the registry
            // hands out for it (e.g. as `documentElement.parentNode`), with
            // the document-only entry points on top. Document members move to
            // generated bindings in P2.5.
            let document_obj = create_js_node(scope, document.clone(), &registry, &document);
            document_method(scope, document_obj, "getElementById", get_element_by_id, doc_external);
            document_method(scope, document_obj, "createElement", create_element, doc_external);
            document_method(scope, document_obj, "createTextNode", create_text_node, doc_external);
            document_method(scope, document_obj, "createComment", create_comment, doc_external);
            document_method(scope, document_obj, "elementFromPoint", element_from_point, doc_external);
            global.set(scope, v8_str(scope, "document").into(), document_obj.into());
            install_audio_factory(scope, &registry, doc_external);

            // Native custom-element registry bindings (Phase 1 of the native
            // custom-element-reaction plan, docs/NATIVE_CUSTOM_ELEMENTS_PLAN.md).
            // `customElements.define` mirrors each definition into the native
            // registry via `__aurora_ce_define_native`; the JS shim still drives
            // upgrade/connection for now. `__aurora_ce_is_defined_native` lets JS
            // (and tests) consult native state.
            let ce_define_fn = v8::FunctionTemplate::builder(ce_define_native)
                .data(doc_external.into())
                .build(scope);
            global.set(
                scope,
                v8_str(scope, "__aurora_ce_define_native").into(),
                ce_define_fn
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );
            let ce_is_defined_fn = v8::FunctionTemplate::builder(ce_is_defined_native)
                .data(doc_external.into())
                .build(scope);
            global.set(
                scope,
                v8_str(scope, "__aurora_ce_is_defined_native").into(),
                ce_is_defined_fn
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );
            let ce_upgrade_candidates_fn =
                v8::FunctionTemplate::builder(ce_upgrade_candidates_native)
                    .data(doc_external.into())
                    .build(scope);
            global.set(
                scope,
                v8_str(scope, "__aurora_ce_upgrade_candidates_native").into(),
                ce_upgrade_candidates_fn
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );
            macro_rules! install_global_fn {
                ($js_name:literal, $callback:expr) => {
                    let function = v8::FunctionTemplate::builder($callback)
                        .data(doc_external.into())
                        .build(scope)
                        .get_function(scope)
                        .expect(
                            "function template yields a function outside of a pending exception",
                        );
                    global.set(scope, v8_str(scope, $js_name).into(), function.into());
                };
            }
            install_global_fn!("__aurora_ce_get_native", ce_get_native);
            install_global_fn!("__aurora_ce_when_defined_native", ce_when_defined_native);
            install_global_fn!(
                "__aurora_ce_construction_stack_top_native",
                ce_construction_stack_top_native
            );
            install_global_fn!("__aurora_ce_state_native", ce_state_native);
            install_global_fn!("__aurora_ce_upgrade_now_native__", ce_upgrade_now_native);

            let ce_has_pending_reaction_fn =
                v8::FunctionTemplate::builder(ce_has_pending_connected_reaction_native)
                    .data(doc_external.into())
                    .build(scope);
            global.set(
                scope,
                v8_str(scope, "__aurora_ce_has_pending_connected_reaction_native").into(),
                ce_has_pending_reaction_fn
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );
            // When native CE reactions are on (the default; see
            // `NodeRegistry::native_ce_reactions`), the JS shim's upgrade path
            // defers connectedCallback to the native reaction queue when one is
            // pending (the trampoline drives it back through connectUpgraded).
            global.set(
                scope,
                v8_str(scope, "__aurora_native_ce_reactions__").into(),
                v8::Boolean::new(scope, registry.native_ce_reactions.get()).into(),
            );

            // Set document structure fields
            let bodies = registry
                .collect_by_tag_dom("body", &document)
                .unwrap_or_else(|| {
                    let mut bodies = Vec::new();
                    query::collect_by_tag(&document, "body", &mut bodies);
                    bodies
                });
            if let Some(body_node) = bodies.first() {
                let js_body = create_js_node(scope, body_node.clone(), &registry, &document);
                document_obj.set(scope, v8_str(scope, "body").into(), js_body.into());
            }

            let heads = registry
                .collect_by_tag_dom("head", &document)
                .unwrap_or_else(|| {
                    let mut heads = Vec::new();
                    query::collect_by_tag(&document, "head", &mut heads);
                    heads
                });
            if let Some(head_node) = heads.first() {
                let js_head = create_js_node(scope, head_node.clone(), &registry, &document);
                document_obj.set(scope, v8_str(scope, "head").into(), js_head.into());
            }

            let htmls = registry
                .collect_by_tag_dom("html", &document)
                .unwrap_or_else(|| {
                    let mut htmls = Vec::new();
                    query::collect_by_tag(&document, "html", &mut htmls);
                    htmls
                });
            if let Some(html_node) = htmls.first() {
                let js_html = create_js_node(scope, html_node.clone(), &registry, &document);
                document_obj.set(
                    scope,
                    v8_str(scope, "documentElement").into(),
                    js_html.into(),
                );
            } else {
                let js_doc = create_js_node(scope, document.clone(), &registry, &document);
                document_obj.set(
                    scope,
                    v8_str(scope, "documentElement").into(),
                    js_doc.into(),
                );
            }

            document_obj.set(scope, v8_str(scope, "defaultView").into(), global.into());

            // document.title
            let titles = registry
                .collect_by_tag_dom("title", &document)
                .unwrap_or_else(|| {
                    let mut titles = Vec::new();
                    query::collect_by_tag(&document, "title", &mut titles);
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

            // Navigator stub.
            let navigator_template = v8::ObjectTemplate::new(scope);
            let navigator_obj = navigator_template
                .new_instance(scope)
                .expect("object template instantiation failed");
            navigator_obj.set(
                scope,
                v8_str(scope, "userAgent").into(),
                v8_str(scope, crate::fetch::http::CHROME_UA).into(),
            );
            global.set(
                scope,
                v8_str(scope, "navigator").into(),
                navigator_obj.into(),
            );

            super::location::install(scope, global, &registry);
            super::history::install(scope, global);

            // Timer and rAF support.
            let window_data =
                v8::External::new(scope, Box::into_raw(Box::new(window.clone())) as *mut _);

            let set_timeout_fn = v8::FunctionTemplate::builder(set_timeout)
                .data(window_data.into())
                .build(scope);
            global.set(
                scope,
                v8_str(scope, "setTimeout").into(),
                set_timeout_fn
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );

            let set_interval_fn = v8::FunctionTemplate::builder(set_interval)
                .data(window_data.into())
                .build(scope);
            global.set(
                scope,
                v8_str(scope, "setInterval").into(),
                set_interval_fn
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );

            let clear_timer_fn = v8::FunctionTemplate::builder(clear_timer)
                .data(window_data.into())
                .build(scope);
            global.set(
                scope,
                v8_str(scope, "clearTimeout").into(),
                clear_timer_fn
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );
            global.set(
                scope,
                v8_str(scope, "clearInterval").into(),
                clear_timer_fn
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );

            let raf_fn = v8::FunctionTemplate::builder(request_animation_frame)
                .data(window_data.into())
                .build(scope);
            global.set(
                scope,
                v8_str(scope, "requestAnimationFrame").into(),
                raf_fn
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );

            let cancel_raf_fn = v8::FunctionTemplate::builder(cancel_animation_frame)
                .data(window_data.into())
                .build(scope);
            global.set(
                scope,
                v8_str(scope, "cancelAnimationFrame").into(),
                cancel_raf_fn
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );

            // Event listeners.
            let registry_data =
                v8::External::new(scope, Box::into_raw(Box::new(registry.clone())) as *mut _);

            let add_event_listener_fn = v8::FunctionTemplate::builder(add_event_listener)
                .data(registry_data.into())
                .build(scope);
            let add_event_listener_js = add_event_listener_fn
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

            let dispatch_event_fn = v8::FunctionTemplate::builder(dispatch_event_global)
                .data(registry_data.into())
                .build(scope);
            let dispatch_event_js = dispatch_event_fn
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
            super::mutation_observer::install(scope, global, registry_data);

            // --- Browser APIs ---
            let network_data = v8::External::new(
                scope,
                Box::into_raw(Box::new(network_tasks.clone())) as *mut _,
            );
            global.set(
                scope,
                v8_str(scope, "__aurora_fetch_sync__").into(),
                v8::FunctionTemplate::builder(aurora_fetch_sync)
                    .data(network_data.into())
                    .build(scope)
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );
            global.set(
                scope,
                v8_str(scope, "__aurora_fetch_start__").into(),
                v8::FunctionTemplate::builder(aurora_fetch_start)
                    .data(network_data.into())
                    .build(scope)
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );
            global.set(
                scope,
                v8_str(scope, "__aurora_fetch_poll__").into(),
                v8::FunctionTemplate::builder(aurora_fetch_poll)
                    .data(network_data.into())
                    .build(scope)
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );
            global.set(
                scope,
                v8_str(scope, "__aurora_fetch_read__").into(),
                v8::FunctionTemplate::builder(aurora_fetch_read)
                    .data(network_data.into())
                    .build(scope)
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );
            global.set(
                scope,
                v8_str(scope, "__aurora_fetch_abort__").into(),
                v8::FunctionTemplate::builder(aurora_fetch_abort)
                    .data(network_data.into())
                    .build(scope)
                    .get_function(scope)
                    .expect("function template yields a function outside of a pending exception")
                    .into(),
            );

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

            super::crypto::install(scope, global);
            super::performance::install(scope, global, registry_data);

            // [width, height, scrollX, scrollY] of the viewport in CSS pixels.
            let view_fn = v8::FunctionTemplate::builder(viewport_view)
                .data(registry_data.into())
                .build(scope)
                .get_function(scope)
                .expect("function template yields a function outside of a pending exception");
            global.set(scope, v8_str(scope, "__aurora_view__").into(), view_fn.into());

            // __aurora_scroll_to__(x, y): window.scrollTo after option parsing.
            let scroll_fn = v8::FunctionTemplate::builder(viewport_scroll_to)
                .data(registry_data.into())
                .build(scope)
                .get_function(scope)
                .expect("function template yields a function outside of a pending exception");
            global.set(scope, v8_str(scope, "__aurora_scroll_to__").into(), scroll_fn.into());

            let observe_resizes_fn = v8::FunctionTemplate::builder(observe_resizes)
                .data(registry_data.into())
                .build(scope)
                .get_function(scope)
                .expect("function template yields a function outside of a pending exception");
            global.set(scope, v8_str(scope, "__aurora_observe_resizes__").into(), observe_resizes_fn.into());

            // __aurora_match_media__(query): [matches, serialized_media].
            let match_media_fn = v8::FunctionTemplate::builder(match_media_query)
                .data(registry_data.into())
                .build(scope)
                .get_function(scope)
                .expect("function template yields a function outside of a pending exception");
            global.set(scope, v8_str(scope, "__aurora_match_media__").into(), match_media_fn.into());

            let get_computed_style_fn = v8::FunctionTemplate::builder(
                super::style_class::computed_style::get_computed_style,
            )
            .data(registry_data.into())
            .build(scope)
            .get_function(scope)
            .expect("function template yields a function outside of a pending exception");
            global.set(
                scope,
                v8_str(scope, "getComputedStyle").into(),
                get_computed_style_fn.into(),
            );

            let observe_fn = v8::FunctionTemplate::builder(observe_intersections)
                .data(registry_data.into())
                .build(scope)
                .get_function(scope)
                .expect("function template yields a function outside of a pending exception");
            global.set(scope, v8_str(scope, "__aurora_observe_intersections__").into(), observe_fn.into());

            global.set(
                scope,
                v8_str(scope, "devicePixelRatio").into(),
                v8::Number::new(scope, 1.0).into(),
            );

            // Storage
            super::storage::install(
                scope,
                global,
                &registry,
                window.borrow().storage.clone(),
                window.borrow().session.clone(),
            );

            // Web Streams (installed before Response/fetch)
            super::streams::install(scope);

            // Networking polyfills
            {
                v8::tc_scope!(let scope, scope);
                let polyfill = r#"
                    function __aurora_request_url__(input) {
                        var raw = input;
                        if (input && typeof input === 'object' && typeof input.url === 'string') {
                            raw = input.url;
                        }
                        raw = String(raw || '');
                        var base = globalThis.location && globalThis.location.href;
                        try {
                            if (base && /^https?:/i.test(base)) {
                                return new URL(raw, base).href;
                            }
                            return new URL(raw).href;
                        } catch (e) {
                            if (raw.indexOf('//') === 0 && globalThis.location && globalThis.location.protocol &&
                                /^https?:$/i.test(globalThis.location.protocol)) {
                                return globalThis.location.protocol + raw;
                            }
                            if (raw.charAt(0) === '/' && globalThis.location && globalThis.location.origin &&
                                globalThis.location.origin !== 'null') {
                                return globalThis.location.origin + raw;
                            }
                            return raw;
                        }
                    }

                    function __aurora_copy_headers__(target, init) {
                        if (!init) return target;
                        if (Array.isArray(init)) {
                            for (var i = 0; i < init.length; i++) {
                                if (init[i] && init[i].length >= 2) target.append(init[i][0], init[i][1]);
                            }
                            return target;
                        }
                        if (typeof init.forEach === 'function') {
                            init.forEach(function(value, name) { target.set(name, value); });
                            return target;
                        }
                        for (var name in init) {
                            if (Object.prototype.hasOwnProperty.call(init, name)) target.set(name, init[name]);
                        }
                        return target;
                    }

                    function __aurora_serialize_headers__(headers) {
                        var fields = [];
                        __aurora_copy_headers__({
                            set: function(name, value) {
                                fields.push(encodeURIComponent(String(name).toLowerCase()) + '=' +
                                    encodeURIComponent(String(value)));
                            },
                            append: function(name, value) { this.set(name, value); }
                        }, headers);
                        return fields.join('&');
                    }

                    function __aurora_deserialize_headers__(encoded) {
                        var headers = new Headers();
                        if (!encoded) return headers;
                        String(encoded).split('&').forEach(function(field) {
                            if (!field) return;
                            var eq = field.indexOf('=');
                            var name = decodeURIComponent(eq >= 0 ? field.slice(0, eq) : field);
                            var value = decodeURIComponent(eq >= 0 ? field.slice(eq + 1) : '');
                            headers.append(name, value);
                        });
                        return headers;
                    }

                    // Binary bodies reach Rust as bytes; everything else as text.
                    var __aurora_utf8_decoder__ = new TextDecoder();
                    var __aurora_utf8_encoder__ = new TextEncoder();

                    function __aurora_request_body__(body) {
                        if (body == null) return '';
                        if (body instanceof ArrayBuffer || ArrayBuffer.isView(body)) return body;
                        if (typeof Blob === 'function' && body instanceof Blob && body._bytes instanceof Uint8Array) {
                            return body._bytes;
                        }
                        return String(body);
                    }

                    function __aurora_to_array_buffer__(body) {
                        if (body == null) return new ArrayBuffer(0);
                        if (body instanceof ArrayBuffer) return body.slice(0);
                        if (ArrayBuffer.isView(body)) {
                            return body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength);
                        }
                        if (typeof Blob === 'function' && body instanceof Blob && body._bytes instanceof Uint8Array) {
                            var b = body._bytes;
                            return b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength);
                        }
                        var encoded = __aurora_utf8_encoder__.encode(String(body));
                        return encoded.buffer.slice(encoded.byteOffset, encoded.byteOffset + encoded.byteLength);
                    }

                    function __aurora_result_bytes__(result) {
                        if (result && result.bodyBytes instanceof ArrayBuffer) {
                            return result.bodyBytes;
                        }
                        return __aurora_to_array_buffer__(result && result.body != null ? String(result.body) : '');
                    }

                    function __aurora_result_text__(result) {
                        if (result && result.bodyBytes instanceof ArrayBuffer) {
                            return __aurora_utf8_decoder__.decode(result.bodyBytes);
                        }
                        return result && result.body != null ? String(result.body) : '';
                    }

                    function __aurora_abort_reason__(signal) {
                        if (signal && signal.reason !== undefined) return signal.reason;
                        if (typeof DOMException === 'function') {
                            return new DOMException('The operation was aborted.', 'AbortError');
                        }
                        var err = new Error('The operation was aborted.');
                        err.name = 'AbortError';
                        return err;
                    }

                    function __aurora_create_wire_stream__(id, signal) {
                        var done = false;
                        var timer = null;
                        var ctrlRef = null;
                        function cleanup() {
                            if (timer !== null) {
                                clearTimeout(timer);
                                timer = null;
                            }
                            if (signal && typeof signal.removeEventListener === 'function') {
                                signal.removeEventListener('abort', onAbort);
                            }
                        }
                        function onAbort() {
                            if (done) return;
                            done = true;
                            cleanup();
                            if (typeof globalThis.__aurora_fetch_abort__ === 'function') {
                                try { globalThis.__aurora_fetch_abort__(id); } catch (e) {}
                            }
                            if (ctrlRef) ctrlRef.error(__aurora_abort_reason__(signal));
                        }
                        return new ReadableStream({
                            start: function(controller) {
                                ctrlRef = controller;
                                if (signal) {
                                    if (signal.aborted) {
                                        onAbort();
                                    } else if (typeof signal.addEventListener === 'function') {
                                        signal.addEventListener('abort', onAbort, { once: true });
                                    }
                                }
                            },
                            pull: function(controller) {
                                if (done) return Promise.resolve();
                                return new Promise(function(resolve) {
                                    function step() {
                                        timer = null;
                                        if (done) { resolve(); return; }
                                        var chunk;
                                        try {
                                            chunk = globalThis.__aurora_fetch_read__(id);
                                        } catch (e) {
                                            done = true;
                                            cleanup();
                                            controller.error(e);
                                            resolve();
                                            return;
                                        }
                                        if (chunk === null) {
                                            timer = setTimeout(step, 4);
                                            return;
                                        }
                                        if (chunk.error) {
                                            done = true;
                                            cleanup();
                                            controller.error(new Error(chunk.error));
                                            resolve();
                                            return;
                                        }
                                        if (chunk.done) {
                                            done = true;
                                            cleanup();
                                            controller.close();
                                            resolve();
                                            return;
                                        }
                                        controller.enqueue(new Uint8Array(chunk.bytes));
                                        resolve();
                                    }
                                    step();
                                });
                            },
                            cancel: function() {
                                if (done) return;
                                done = true;
                                cleanup();
                                if (typeof globalThis.__aurora_fetch_abort__ === 'function') {
                                    try { globalThis.__aurora_fetch_abort__(id); } catch (e) {}
                                }
                            }
                        });
                    }

                    function __aurora_request_async__(url, method, body, headers, signal) {
                        return new Promise(function(resolve, reject) {
                            if (signal && signal.aborted) {
                                reject(__aurora_abort_reason__(signal));
                                return;
                            }
                            var id;
                            try {
                                id = globalThis.__aurora_fetch_start__(url, method, body, headers);
                            } catch (error) {
                                reject(error);
                                return;
                            }
                            var settled = false;
                            var timer = null;
                            function cleanup() {
                                if (timer !== null) {
                                    clearTimeout(timer);
                                    timer = null;
                                }
                                if (signal && typeof signal.removeEventListener === 'function') {
                                    signal.removeEventListener('abort', onAbort);
                                }
                            }
                            function onAbort() {
                                if (settled) return;
                                settled = true;
                                cleanup();
                                if (typeof globalThis.__aurora_fetch_abort__ === 'function') {
                                    try { globalThis.__aurora_fetch_abort__(id); } catch (e) {}
                                }
                                reject(__aurora_abort_reason__(signal));
                            }
                            if (signal && typeof signal.addEventListener === 'function') {
                                signal.addEventListener('abort', onAbort, { once: true });
                            }
                            function poll() {
                                timer = null;
                                if (settled) return;
                                var result;
                                try { result = globalThis.__aurora_fetch_poll__(id); }
                                catch (error) {
                                    settled = true;
                                    cleanup();
                                    reject(error);
                                    return;
                                }
                                if (result === null) {
                                    timer = setTimeout(poll, 4);
                                    return;
                                }
                                settled = true;
                                cleanup();
                                resolve(result);
                            }
                            timer = setTimeout(poll, 0);
                        });
                    }

                    globalThis.XMLHttpRequest = function() {
                        this.readyState = 0;
                        this.status = 0;
                        this.statusText = "";
                        this.responseURL = "";
                        this.responseText = "";
                        this.response = null;
                        this.responseType = "";
                        this.onreadystatechange = null;
                        this.onload = null;
                        this.onerror = null;
                        this.onabort = null;
                        this.onprogress = null;
                        this.onloadstart = null;
                        this.onloadend = null;
                        this._listeners = {};
                        this._requestHeaders = new Headers();
                        this._responseHeaders = new Headers();
                        this._inFlight = false;
                        this._abortController = null;
                        this._sendSeq = 0;
                    };
                    globalThis.XMLHttpRequest.prototype._cancelInFlight = function() {
                        this._sendSeq++;
                        this._inFlight = false;
                        var ctrl = this._abortController;
                        this._abortController = null;
                        if (ctrl) ctrl.abort();
                        var sid = this._streamId;
                        this._streamId = null;
                        if (sid != null && typeof globalThis.__aurora_fetch_abort__ === 'function') {
                            try { globalThis.__aurora_fetch_abort__(sid); } catch (e) {}
                        }
                    };
                    globalThis.XMLHttpRequest.prototype.open = function(method, url, async) {
                        this._cancelInFlight();
                        this._method = method;
                        this._url = url;
                        this._async = async !== false;
                        this.status = 0;
                        this.statusText = "";
                        this.responseURL = "";
                        this.responseText = "";
                        this.response = null;
                        this._requestHeaders = new Headers();
                        this._responseHeaders = new Headers();
                        this.readyState = 1;
                    };
                    globalThis.XMLHttpRequest.prototype._emit = function(type, extra) {
                        var evt = { type: type, target: this, currentTarget: this };
                        if (extra) {
                            for (var k in extra) evt[k] = extra[k];
                        }
                        var listeners = this._listeners && this._listeners[type] ? this._listeners[type].slice() : [];
                        for (var i = 0; i < listeners.length; i++) {
                            try { listeners[i].call(this, evt); } catch (e) {}
                        }
                        var handler = this['on' + type];
                        if (typeof handler === 'function') {
                            try { handler.call(this, evt); } catch (e) {}
                        }
                    };
                    globalThis.XMLHttpRequest.prototype.send = function(body) {
                        var self = this;
                        var seq = ++this._sendSeq;
                        var method = (this._method || 'GET').toUpperCase();
                        var url = __aurora_request_url__(this._url || '');
                        var requestBody = __aurora_request_body__(body);
                        var requestHeaders = __aurora_serialize_headers__(this._requestHeaders);
                        if (globalThis.__aurora_debug_youtube__) {
                            console.log('[yt-net] xhr ' + method + ' ' + url);
                        }
                        function finish(result) {
                            if (seq !== self._sendSeq) return;
                            self._responseHeaders = __aurora_deserialize_headers__(result && result.headers);
                            if (result && result.ok && result.streaming) {
                                self.status = Number(result.status) || 0;
                                self.statusText = result.statusText != null ? String(result.statusText) : "";
                                self.responseURL = url;
                                var contentLength = Number(self._responseHeaders.get("content-length") || 0);
                                var computable = contentLength > 0;
                                var streamId = result.id;
                                var rt = self.responseType || "";
                                var chunks = [];
                                var loaded = 0;
                                self._streamId = streamId;
                                self.readyState = 2;
                                self._emit('readystatechange');
                                if (seq !== self._sendSeq) return;
                                function readNext() {
                                    if (seq !== self._sendSeq) return;
                                    var chunk;
                                    try { chunk = globalThis.__aurora_fetch_read__(streamId); }
                                    catch (e) {
                                        self._streamId = null;
                                        finish({ ok: false, status: 0, error: String(e) });
                                        return;
                                    }
                                    if (chunk === null) {
                                        setTimeout(readNext, 4);
                                        return;
                                    }
                                    if (chunk.error) {
                                        self._streamId = null;
                                        finish({ ok: false, status: 0, error: chunk.error });
                                        return;
                                    }
                                    if (chunk.done) {
                                        self._streamId = null;
                                        self._inFlight = false;
                                        self._abortController = null;
                                        var out = new Uint8Array(loaded);
                                        var offset = 0;
                                        for (var i = 0; i < chunks.length; i++) {
                                            out.set(chunks[i], offset);
                                            offset += chunks[i].byteLength;
                                        }
                                        if (rt === "arraybuffer") {
                                            self.response = out.buffer;
                                            self.responseText = "";
                                        } else if (rt === "blob") {
                                            var contentType = self._responseHeaders.get("content-type") || "";
                                            self.response = new Blob([out.buffer], { type: contentType });
                                            self.responseText = "";
                                        } else {
                                            self.responseText = __aurora_utf8_decoder__.decode(out);
                                            if (rt === "json") {
                                                try { self.response = JSON.parse(self.responseText || "null"); }
                                                catch (e) { self.response = null; }
                                            } else {
                                                self.response = self.responseText;
                                            }
                                        }
                                        var finalProgress = { lengthComputable: true, loaded: loaded, total: loaded };
                                        self.readyState = 4;
                                        self._emit('readystatechange');
                                        if (seq !== self._sendSeq) return;
                                        self._emit('load', finalProgress);
                                        self._emit('loadend', finalProgress);
                                        return;
                                    }
                                    var piece = new Uint8Array(chunk.bytes);
                                    chunks.push(piece);
                                    loaded += piece.byteLength;
                                    if (rt === "" || rt === "text") {
                                        self.responseText += __aurora_utf8_decoder__.decode(piece, { stream: true });
                                        self.response = self.responseText;
                                    }
                                    self.readyState = 3;
                                    self._emit('readystatechange');
                                    if (seq !== self._sendSeq) return;
                                    self._emit('progress', {
                                        lengthComputable: computable,
                                        loaded: loaded,
                                        total: computable ? contentLength : 0
                                    });
                                    if (seq !== self._sendSeq) return;
                                    setTimeout(readNext, 0);
                                }
                                readNext();
                                return;
                            }
                            self._inFlight = false;
                            self._abortController = null;
                            self._streamId = null;
                            if (result && result.ok) {
                                self.status = Number(result.status) || 0;
                                self.statusText = result.statusText != null ? String(result.statusText) : "";
                                self.responseURL = url;
                                var rt = self.responseType || "";
                                var bytes = null;
                                var byteLen = 0;
                                if (rt === "arraybuffer" || rt === "blob") {
                                    bytes = __aurora_result_bytes__(result);
                                    byteLen = bytes.byteLength;
                                    self.responseText = "";
                                } else {
                                    self.responseText = __aurora_result_text__(result);
                                    byteLen = result.bodyBytes instanceof ArrayBuffer
                                        ? result.bodyBytes.byteLength
                                        : self.responseText.length;
                                }
                                self.readyState = 2;
                                self._emit('readystatechange');
                                if (seq !== self._sendSeq) return;
                                self.readyState = 3;
                                self._emit('readystatechange');
                                if (seq !== self._sendSeq) return;
                                var progress = { lengthComputable: true, loaded: byteLen, total: byteLen };
                                self._emit('progress', progress);
                                if (seq !== self._sendSeq) return;
                                if (rt === "arraybuffer") {
                                    self.response = bytes;
                                } else if (rt === "blob") {
                                    var contentType = self._responseHeaders.get("content-type") || "";
                                    self.response = new Blob([bytes], { type: contentType });
                                } else if (rt === "json") {
                                    try { self.response = JSON.parse(self.responseText || "null"); }
                                    catch (e) { self.response = null; }
                                } else {
                                    self.response = self.responseText;
                                }
                                if (globalThis.__aurora_debug_youtube__) {
                                    console.log('[yt-net] xhr-done status=' + self.status +
                                        ' bytes=' + byteLen + ' ' + url);
                                }
                                self.readyState = 4;
                                self._emit('readystatechange');
                                if (seq !== self._sendSeq) return;
                                self._emit('load', progress);
                                self._emit('loadend', progress);
                            } else {
                                self.readyState = 4;
                                self.status = result && result.status ? result.status : 0;
                                self.statusText = "";
                                self.responseText = "";
                                self.response = null;
                                if (globalThis.__aurora_debug_youtube__) {
                                    console.log('[yt-net] xhr-fail status=' + self.status +
                                        ' error=' + (result && result.error ? result.error : '') + ' ' + url);
                                }
                                self._emit('readystatechange');
                                if (seq !== self._sendSeq) return;
                                self._emit('error');
                                self._emit('loadend');
                            }
                        }

                        if (this._async === false) {
                            var result = null;
                            try {
                                result = globalThis.__aurora_fetch_sync__(url, method, requestBody, requestHeaders);
                            } catch (error) {
                                result = { ok: false, status: 0, error: String(error) };
                            }
                            finish(result);
                            return;
                        }
                        var ctrl = typeof AbortController === 'function' ? new AbortController() : null;
                        this._inFlight = true;
                        this._abortController = ctrl;
                        __aurora_request_async__(url, method, requestBody, requestHeaders, ctrl ? ctrl.signal : null).then(
                            finish,
                            function(error) {
                                if (seq !== self._sendSeq) return;
                                finish({ ok: false, status: 0, error: String(error) });
                            }
                        );
                    };
                    globalThis.XMLHttpRequest.prototype.setRequestHeader = function(name, value) {
                        if (this.readyState !== 1) return;
                        this._requestHeaders.append(name, value);
                    };
                    globalThis.XMLHttpRequest.prototype.getResponseHeader = function(name) {
                        return this._responseHeaders.get(name);
                    };
                    globalThis.XMLHttpRequest.prototype.getAllResponseHeaders = function() {
                        var lines = [];
                        this._responseHeaders.forEach(function(value, name) {
                            lines.push(name + ': ' + value);
                        });
                        return lines.length ? lines.join('\r\n') + '\r\n' : '';
                    };
                    globalThis.XMLHttpRequest.prototype.abort = function() {
                        var wasInFlight = this._inFlight;
                        this._cancelInFlight();
                        if (wasInFlight) {
                            this.readyState = 4;
                            this.status = 0;
                            this.statusText = "";
                            this.responseText = "";
                            this.response = null;
                            this._emit('readystatechange');
                            this._emit('abort');
                            this._emit('loadend');
                        }
                        this.readyState = 0;
                    };
                    globalThis.XMLHttpRequest.prototype.addEventListener = function(type, listener) {
                        if (typeof listener !== 'function') return;
                        (this._listeners[type] || (this._listeners[type] = [])).push(listener);
                    };
                    globalThis.XMLHttpRequest.prototype.removeEventListener = function(type, listener) {
                        var list = this._listeners && this._listeners[type];
                        if (!list) return;
                        this._listeners[type] = list.filter(function(fn) { return fn !== listener; });
                    };
                    globalThis.XMLHttpRequest.UNSENT = 0;
                    globalThis.XMLHttpRequest.OPENED = 1;
                    globalThis.XMLHttpRequest.HEADERS_RECEIVED = 2;
                    globalThis.XMLHttpRequest.LOADING = 3;
                    globalThis.XMLHttpRequest.DONE = 4;

                    globalThis.fetch = function(url, options) {
                        var method = (options && options.method)
                            ? options.method.toUpperCase()
                            : (url && typeof url === 'object' && url.method ? String(url.method).toUpperCase() : 'GET');
                        var requestUrl = __aurora_request_url__(url);
                        var rawBody = options && options.body != null
                            ? options.body
                            : (url && typeof url === 'object' ? url.body : null);
                        var requestHeaders = new Headers(url && typeof url === 'object' ? url.headers : null);
                        __aurora_copy_headers__(requestHeaders, options && options.headers);
                        var signal = (options && options.signal) || (url && typeof url === 'object' ? url.signal : null);
                        function sendWithBody(bodyValue) {
                            var requestBody = __aurora_request_body__(bodyValue);
                            if (globalThis.__aurora_debug_youtube__) {
                                console.log('[yt-net] fetch ' + method + ' ' + requestUrl);
                            }
                            return __aurora_request_async__(
                                requestUrl,
                                method,
                                requestBody,
                                __aurora_serialize_headers__(requestHeaders),
                                signal
                            ).then(function(result) {
                                if (result.ok) {
                                    var status = result.status;
                                    var headers = __aurora_deserialize_headers__(result.headers);
                                    if (result.streaming) {
                                        if (status === 204 || status === 304) {
                                            if (typeof globalThis.__aurora_fetch_abort__ === 'function') {
                                                try { globalThis.__aurora_fetch_abort__(result.id); } catch (e) {}
                                            }
                                            return new Response(null, {
                                                status: status,
                                                statusText: result.statusText || String(status),
                                                headers: headers,
                                                url: requestUrl
                                            });
                                        }
                                        var wireStream = __aurora_create_wire_stream__(result.id, signal);
                                        return new Response(wireStream, {
                                            status: status,
                                            statusText: result.statusText || String(status),
                                            headers: headers,
                                            url: requestUrl
                                        });
                                    }
                                    var bytes = __aurora_result_bytes__(result);
                                    if (globalThis.__aurora_debug_youtube__) {
                                        console.log('[yt-net] fetch-done status=' + status +
                                            ' bytes=' + bytes.byteLength + ' ' + requestUrl);
                                    }
                                    var resp = new Response(null, {
                                        status: status,
                                        statusText: result.statusText || String(status),
                                        headers: headers,
                                        url: requestUrl,
                                        _ownedBytes: bytes,
                                        _hasBody: status !== 204 && status !== 304
                                    });
                                    return resp;
                                } else {
                                    if (globalThis.__aurora_debug_youtube__) {
                                        console.log('[yt-net] fetch-fail status=' + result.status +
                                            ' error=' + (result.error || '') + ' ' + requestUrl);
                                    }
                                    throw new Error(result.error || ("Network error " + result.status));
                                }
                            }, function(e) {
                                if (globalThis.__aurora_debug_youtube__) {
                                    console.log('[yt-net] fetch-throw ' + requestUrl + ' ' + e);
                                }
                                throw e;
                            });
                        }
                        if (typeof ReadableStream === 'function' && rawBody instanceof ReadableStream) {
                            return __aurora_read_stream_bytes__(rawBody).then(function(buf) {
                                return sendWithBody(new Uint8Array(buf));
                            });
                        }
                        return sendWithBody(rawBody);
                    };

                    globalThis.Headers = function(init) {
                        var m = {};
                        this._m = m;
                        this.get = function(k) { return m[(''+k).toLowerCase()] || null; };
                        this.set = function(k, v) { m[(''+k).toLowerCase()] = ''+v; };
                        this.has = function(k) { return (''+k).toLowerCase() in m; };
                        this.append = function(k, v) {
                            k = (''+k).toLowerCase();
                            m[k] = k in m ? m[k] + ', ' + v : ''+v;
                        };
                        this.delete = function(k) { delete m[(''+k).toLowerCase()]; };
                        this.forEach = function(fn) { for (var k in m) fn(m[k], k, this); };
                        __aurora_copy_headers__(this, init);
                    };
                    globalThis.Request = function(url, init) {
                        this.url = __aurora_request_url__(url);
                        this.method = (init && init.method) || (url && url.method) || 'GET';
                        this.body = init && init.body != null ? init.body : (url && url.body != null ? url.body : null);
                        this.headers = new Headers(url && url.headers);
                        __aurora_copy_headers__(this.headers, init && init.headers);
                        this.signal = (init && init.signal) || (url && url.signal) || null;
                    };
                    function __aurora_read_stream_bytes__(stream) {
                        var reader = stream.getReader();
                        var chunks = [];
                        var total = 0;
                        function step() {
                            return reader.read().then(function(res) {
                                if (res.done) {
                                    var out = new Uint8Array(total);
                                    var offset = 0;
                                    for (var i = 0; i < chunks.length; i++) {
                                        out.set(chunks[i], offset);
                                        offset += chunks[i].byteLength;
                                    }
                                    return out.buffer;
                                }
                                var v = res.value;
                                var bytes;
                                if (v instanceof Uint8Array) {
                                    bytes = v;
                                } else if (v instanceof ArrayBuffer) {
                                    bytes = new Uint8Array(v);
                                } else if (ArrayBuffer.isView(v)) {
                                    bytes = new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
                                } else if (v != null) {
                                    bytes = __aurora_utf8_encoder__.encode(String(v));
                                } else {
                                    bytes = new Uint8Array(0);
                                }
                                chunks.push(bytes);
                                total += bytes.byteLength;
                                return step();
                            });
                        }
                        return step();
                    }
                    globalThis.Response = function Response(body, init) {
                        var isStream = typeof ReadableStream === 'function' && body instanceof ReadableStream;
                        this._hasBody = isStream || (init && init._ownedBytes instanceof ArrayBuffer && init._hasBody !== false) || body != null;
                        this._stream = isStream ? body : undefined;
                        this._bytes = isStream
                            ? null
                            : ((init && init._ownedBytes instanceof ArrayBuffer)
                                ? init._ownedBytes
                                : __aurora_to_array_buffer__(body));
                        this.status = (init && init.status != null) ? Number(init.status) : 200;
                        this.statusText = (init && init.statusText != null) ? String(init.statusText) : '';
                        this.ok = this.status >= 200 && this.status < 300;
                        this.url = (init && init.url) || '';
                        this.headers = (init && init.headers instanceof Headers)
                            ? init.headers
                            : new Headers(init && init.headers);
                        this.bodyUsed = false;
                    };
                    Object.defineProperty(globalThis.Response.prototype, 'body', {
                        get: function() {
                            if (!this._hasBody) return null;
                            if (this._stream === undefined) {
                                var self = this;
                                var buf = this._bytes || new ArrayBuffer(0);
                                this._stream = new ReadableStream({
                                    pull: function(controller) {
                                        self.bodyUsed = true;
                                        if (buf.byteLength > 0) {
                                            controller.enqueue(new Uint8Array(buf.slice(0)));
                                        }
                                        controller.close();
                                    }
                                });
                            }
                            return this._stream;
                        },
                        enumerable: true,
                        configurable: true
                    });
                    globalThis.Response.prototype._consumeBytes = function() {
                        this.bodyUsed = true;
                        if (this._bytes === null && this._stream) {
                            return __aurora_read_stream_bytes__(this._stream);
                        }
                        return Promise.resolve((this._bytes || new ArrayBuffer(0)).slice(0));
                    };
                    globalThis.Response.prototype.arrayBuffer = function() {
                        return this._consumeBytes();
                    };
                    globalThis.Response.prototype.bytes = function() {
                        return this._consumeBytes().then(function(buf) { return new Uint8Array(buf); });
                    };
                    globalThis.Response.prototype.text = function() {
                        return this._consumeBytes().then(function(buf) { return __aurora_utf8_decoder__.decode(buf); });
                    };
                    globalThis.Response.prototype.json = function() {
                        return this.text().then(function(text) { return JSON.parse(text); });
                    };
                    globalThis.Response.prototype.blob = function() {
                        var type = this.headers.get('content-type') || '';
                        return this._consumeBytes().then(function(buf) { return new Blob([buf], { type: type }); });
                    };
                    globalThis.Response.prototype.clone = function() {
                        var clonedHeaders = new Headers();
                        __aurora_copy_headers__(clonedHeaders, this.headers);
                        if (this._bytes === null && this._stream) {
                            var branches = this._stream.tee();
                            this._stream = branches[0];
                            return new Response(branches[1], {
                                status: this.status,
                                statusText: this.statusText,
                                headers: clonedHeaders,
                                url: this.url
                            });
                        }
                        return new Response(null, {
                            status: this.status,
                            statusText: this.statusText,
                            headers: clonedHeaders,
                            url: this.url,
                            _ownedBytes: (this._bytes || new ArrayBuffer(0)).slice(0),
                            _hasBody: this._hasBody
                        });
                    };
                    globalThis.URL = function(u, base) {
                        this.href = u; this.origin = ''; this.protocol = ''; this.host = ''; this.hostname = '';
                        this.port = ''; this.pathname = ''; this.search = ''; this.hash = '';
                        this.toString = function() { return this.href; };
                    };
                    globalThis.URLSearchParams = function(init) {
                        var m = {}; if (typeof init === 'string') {
                            init.replace(/^\?/, '').split('&').forEach(function(p){ if (!p) return; var i = p.indexOf('='); if (i<0) m[p]=''; else m[p.slice(0,i)] = decodeURIComponent(p.slice(i+1)); });
                        }
                        this._m = m;
                        this.get = function(k){ return k in m ? m[k] : null; };
                        this.set = function(k,v){ m[k] = ''+v; };
                        this.has = function(k){ return k in m; };
                        this.append = this.set;
                        this.delete = function(k){ delete m[k]; };
                        this.toString = function(){ var o=[]; for (var k in m) o.push(encodeURIComponent(k)+'='+encodeURIComponent(m[k])); return o.join('&'); };
                        this.forEach = function(fn){ for (var k in m) fn(m[k], k, this); };
                    };
                "#;
                if let Err(e) = compile_and_run(scope, polyfill) {
                    log::warn!(target: "aurora::js", "[JS] bootstrap networking failed: {e}");
                }

                // V8-specific base/post shims plus shared polyfills. Order matters: v8_base adds
                // EventTarget members/queueMicrotask that event_constructors and
                // custom_elements build on; v8_post wires document-dependent
                // pieces and primes the custom-element registry.
                let bootstrap_blocks: [(&str, &str); 5] = [
                    ("v8-base", include_str!("../js_polyfills/v8_base.js")),
                    (
                        "event-constructors",
                        include_str!("../js_polyfills/event_constructors.js"),
                    ),
                    (
                        "trusted-types",
                        include_str!("../js_polyfills/trusted_types.js"),
                    ),
                    (
                        "custom-elements",
                        include_str!("../js_polyfills/custom_elements.js"),
                    ),
                    ("css-stub", include_str!("../js_polyfills/css_stub.js")),
                ];
                registry.ce_registry.set_bootstrap_phase(true);
                for (label, source) in bootstrap_blocks {
                    if let Err(e) = compile_and_run(scope, source) {
                        log::warn!(target: "aurora::js", "[JS] bootstrap {label} failed: {e}");
                    }
                }
                super::media_source::install(scope);
                if let Err(e) = compile_and_run(scope, include_str!("../js_polyfills/v8_post.js")) {
                    log::warn!(target: "aurora::js", "[JS] bootstrap v8-post failed: {e}");
                }
                registry.ce_registry.set_bootstrap_phase(false);

                if crate::fetch::replay::start_time_ms().is_some() {
                    let clock_ms = v8::FunctionTemplate::new(scope, super::determinism::clock_ms)
                        .get_function(scope)
                        .expect("function template yields a function outside of a pending exception");
                    let global = v8::Local::new(scope, &context).global(scope);
                    global.set(scope, v8_str(scope, "__aurora_clock_ms").into(), clock_ms.into());
                }
                if let Some(start_ms) = crate::fetch::replay::start_time_ms()
                    && let Err(e) =
                        compile_and_run(scope, &super::determinism::pin_date_script(start_ms))
                {
                    log::warn!(target: "aurora::js", "[JS] pinning Date for replay failed: {e}");
                }

                if matches!(
                    std::env::var("AURORA_DEBUG_YOUTUBE").as_deref(),
                    Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
                ) {
                    let _ = compile_and_run(scope, "globalThis.__aurora_debug_youtube__ = true;");
                }

                if std::env::var("AURORA_TRACE_STAMP").is_ok() {
                    let _ = compile_and_run(scope, "globalThis.__AURORA_TRACE_STAMP__ = true;");
                }
                // Custom-element lifecycle tracer (see custom_elements.js). AURORA_TRACE_CE
                // enables it; AURORA_TRACE_CE_FILTER (comma-separated name substrings) narrows
                // output to specific elements, e.g. "ytd-app,ytd-topbar-logo-renderer".
                if matches!(
                    std::env::var("AURORA_TRACE_CE").as_deref(),
                    Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
                ) {
                    let _ = compile_and_run(scope, "globalThis.__aurora_ce_trace__ = true;");
                    if let Ok(filter) = std::env::var("AURORA_TRACE_CE_FILTER") {
                        let list = filter
                            .split(',')
                            .map(|s| s.trim())
                            .filter(|s| !s.is_empty())
                            .map(|s| format!("{s:?}"))
                            .collect::<Vec<_>>()
                            .join(",");
                        let _ = compile_and_run(
                            scope,
                            &format!("globalThis.__aurora_ce_trace_filter__ = [{list}];"),
                        );
                    }
                }
                if matches!(
                    std::env::var("AURORA_DEBUG_SHADYCSS").as_deref(),
                    Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
                ) {
                    let _ = compile_and_run(scope, "globalThis.__aurora_debug_shadycss__ = true;");
                }
            }

            v8::Global::new(scope, context)
        };
        // Leave the isolate un-entered at rest; every V8-touching method
        // re-enters it via `entered()`. See `EnteredIsolate`.
        unsafe { isolate.exit() };
        Self {
            isolate,
            context,
            window,
            _network_tasks: network_tasks,
            registry,
            document,
        }
    }

    /// Make this runtime's isolate the thread's current isolate until the
    /// returned guard drops. Must be taken before creating any scope on
    /// `self.isolate`. The guard holds a raw pointer (not a borrow) so scope
    /// macros can still borrow the isolate mutably while it is alive.
    fn entered(&mut self) -> EnteredIsolate {
        let isolate: &v8::Isolate = &self.isolate;
        unsafe { isolate.enter() };
        EnteredIsolate {
            isolate: isolate as *const v8::Isolate,
        }
    }

    /// Evaluate a script and return its completion value as a string.
    /// Test/diagnostic helper; the `JsRuntime` trait only reports errors.
    #[cfg(test)]
    /// Toggle the native-custom-element-reactions A/B flag at runtime, updating
    /// both the native registry and the JS-visible global so the shim's
    /// suppression check stays in sync. Test-only; production reads the env var
    /// at construction.
    #[cfg(test)]
    pub(crate) fn set_native_ce_reactions(&mut self, on: bool) {
        self.registry.native_ce_reactions.set(on);
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        let context = v8::Local::new(scope, &self.context);
        let global = context.global(scope);
        let key = v8_str(scope, "__aurora_native_ce_reactions__");
        let val = v8::Boolean::new(scope, on);
        global.set(scope, key.into(), val.into());
    }

    /// Drain queued native custom-element reactions (Phase 2). Exposed for tests;
    /// in production it runs as part of the MutationObserver-delivery phase
    /// (`deliver_mutation_records`).
    pub(crate) fn drain_custom_element_reactions(&mut self) -> bool {
        if !self.registry.ce_registry.has_pending_reactions() {
            return false;
        }
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        super::custom_elements::drain_reactions(scope, &self.registry)
    }

    #[cfg(test)]
    pub(crate) fn eval_to_string(&mut self, source: &str) -> Result<String, String> {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        compile_and_run(scope, source)
    }

    fn ready_timers(&mut self, now: Instant) -> Vec<super::capture::TimerEntry> {
        let mut ready = Vec::new();
        let mut pending = Vec::new();
        let mut window = self.window.borrow_mut();

        for entry in window.timers.drain(..) {
            if entry.deadline <= now && ready.len() < 100 {
                ready.push(entry);
            } else {
                pending.push(entry);
            }
        }
        window.timers = pending;
        ready
    }

    fn run_js_quiet(&mut self, source: &str) {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let _ = compile_and_run(scope, source);
    }

    /// Calls the `v8_post.js` UI-event hook `name` with `node`'s wrapper and
    /// `numbers`, then runs microtasks, as after any task that ran script.
    /// Returns whether the hook existed and ran.
    fn call_ui_hook(&mut self, name: &str, node: &NodePtr, numbers: &[f64]) -> bool {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let global = scope.get_current_context().global(scope);
        let key = v8_str(scope, name);
        let Some(hook) = global
            .get(scope, key.into())
            .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        else {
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
    fn update_intersections(&mut self) -> bool {
        if !self.registry.observes_intersections.get() || self.registry.is_render_blocked() {
            return false;
        }
        // Counts as work: the caller has to repaint for it.
        let laid_out = crate::js_engine::JsRuntime::perform_style_and_layout(self);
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
        let key = v8_str(scope, "__aurora_update_intersections__");
        let Some(hook) = global
            .get(scope, key.into())
            .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        else {
            return laid_out;
        };
        let notified = hook.call(scope, global.into(), &[]).is_some_and(|value| value.is_true());
        scope.perform_microtask_checkpoint();
        laid_out | notified
    }

    /// ResizeObserver's part of a rendering update: deliver observations
    /// whose size changed in rounds of increasing tree depth, laying out
    /// between rounds, then report an error for any left undelivered (they
    /// are delivered next frame). Runs when layout changed or a target was
    /// added. <https://drafts.csswg.org/resize-observer/#html-event-loop>
    fn update_resize_observations(&mut self) -> bool {
        if !self.registry.observes_resizes.get() || self.registry.is_render_blocked() {
            return false;
        }
        let mut worked = crate::js_engine::JsRuntime::perform_style_and_layout(self);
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
                    crate::js_engine::JsRuntime::perform_style_and_layout(self);
                }
                _ => break,
            }
        }
        let skipped = depth >= 0.0
            && self.call_number_hook("__aurora_report_resize_loop__", depth) == Some(1.0);
        let checked = if skipped { None } else { self.registry.layout_generation() };
        self.registry.resizes_checked.set(checked);
        worked
    }

    /// Calls a global hook with one number and returns its numeric result.
    fn call_number_hook(&mut self, name: &str, arg: f64) -> Option<f64> {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let global = scope.get_current_context().global(scope);
        let key = v8_str(scope, name);
        let hook = global
            .get(scope, key.into())
            .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())?;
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
    fn deliver_image_events(&mut self) -> bool {
        let finished = super::image_load::take_finished(&self.registry);
        for (node, loaded) in &finished {
            self.call_ui_hook("__aurora_fire_load_event__", node, &[f64::from(u8::from(*loaded))]);
        }
        !finished.is_empty()
    }

    /// Fires `load` or `error` at `<link rel="stylesheet">` elements whose fetch finished.
    fn deliver_link_events(&mut self) -> bool {
        let finished = super::link_load::take_finished(&self.registry);
        for (node, loaded) in &finished {
            self.call_ui_hook("__aurora_fire_load_event__", node, &[f64::from(u8::from(*loaded))]);
        }
        !finished.is_empty()
    }

    /// Runs the inserted scripts that are ready, each as `document.currentScript`,
    /// and fires `load` at it (even if it threw) or `error` if it did not load.
    fn run_inserted_scripts(&mut self) -> bool {
        let ready = super::script_load::take_ready(&self.registry);
        for (node, source) in &ready {
            let loaded = match source {
                Ok(source) => {
                    self.call_ui_hook("__aurora_set_current_script__", node, &[]);
                    if let Err(error) = crate::js_engine::JsRuntime::execute(self, source) {
                        log::warn!(target: "aurora::js", "inserted script threw: {error}");
                    }
                    let _ = crate::js_engine::JsRuntime::execute(self, "document.currentScript = null");
                    true
                }
                Err(error) => {
                    log::warn!(target: "aurora::net", "inserted script failed to load: {error}");
                    false
                }
            };
            self.call_ui_hook("__aurora_fire_load_event__", node, &[f64::from(u8::from(loaded))]);
        }
        !ready.is_empty()
    }

    /// Fires `resize` at `window` and `visualViewport`, and `change` at any
    /// tracked `MediaQueryList` whose result flipped, when the viewport changed.
    fn fire_resize_event(&mut self) -> bool {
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
        self.run_js_quiet("__aurora_fire_resize_event__();");
        true
    }

    /// Fires `scroll` at the document (it bubbles to the window) if the
    /// viewport scrolled since the last one, like HTML's "run the scroll steps".
    fn fire_scroll_event(&mut self) -> bool {
        if !self.registry.scroll_event_pending.replace(false) {
            return false;
        }
        self.run_js_quiet("__aurora_fire_scroll_event__();");
        true
    }

    /// Session history traversals and `hashchange` events (history.rs).
    fn run_history_tasks(&mut self) -> bool {
        if !self.registry.history.borrow().has_tasks() {
            return false;
        }
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        let ran = super::history::run_tasks(scope, &self.registry);
        scope.perform_microtask_checkpoint();
        ran
    }

    fn fire_lifecycle_event(&mut self, event_type: &str) {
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

impl Drop for V8Runtime {
    fn drop(&mut self) {
        // `OwnedIsolate::drop` asserts its isolate is the thread's current one
        // and exits it. The runtime keeps its isolate un-entered at rest, so
        // enter here (unbalanced on purpose — the OwnedIsolate exit is the
        // matching exit, and the `isolate` field drops first). This is what
        // lets runtimes (tabs) be dropped in any order.
        let isolate: &v8::Isolate = &self.isolate;
        unsafe { isolate.enter() };
    }
}

fn v8_str<'s>(scope: &v8::PinScope<'s, '_, ()>, s: &str) -> v8::Local<'s, v8::String> {
    v8::String::new(scope, s).expect("failed to create V8 string")
}

fn console_log(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let mut output = String::new();
    for i in 0..args.length() {
        if i > 0 {
            output.push(' ');
        }
        output.push_str(&args.get(i).to_rust_string_lossy(scope));
    }
    println!("{}", output);
}

fn set_timeout(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    add_timer(scope, args, &mut retval, false);
}

fn set_interval(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    add_timer(scope, args, &mut retval, true);
}

fn add_timer(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    retval: &mut v8::ReturnValue,
    is_interval: bool,
) {
    let callback = args.get(0);
    let Ok(callback) = v8::Local::<v8::Function>::try_from(callback) else {
        return;
    };
    let callback_global = v8::Global::new(scope, callback);

    let delay_ms = args.get(1).int32_value(scope).unwrap_or(0).max(0) as u64;
    let duration = Duration::from_millis(delay_ms);

    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let window_ptr = external.value() as *const Rc<RefCell<WindowCapture>>;
    let window_rc = unsafe { &*window_ptr };

    let mut window = window_rc.borrow_mut();
    let id = window.next_timer_id;
    window.next_timer_id += 1;

    window.timers.push(super::capture::TimerEntry {
        id,
        callback: callback_global,
        deadline: crate::clock::now() + duration,
        interval: if is_interval { Some(duration) } else { None },
    });

    retval.set(v8::Integer::new(scope, id as i32).into());
}

fn clear_timer(
    _scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let id = args.get(0).int32_value(_scope).unwrap_or(0) as u32;
    if id == 0 {
        return;
    }

    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let window_ptr = external.value() as *const Rc<RefCell<WindowCapture>>;
    let window_rc = unsafe { &*window_ptr };

    let mut window = window_rc.borrow_mut();
    window.timers.retain(|t| t.id != id);
}

fn request_animation_frame(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let callback = args.get(0);
    let Ok(callback) = v8::Local::<v8::Function>::try_from(callback) else {
        return;
    };
    let callback_global = v8::Global::new(scope, callback);

    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let window_ptr = external.value() as *const Rc<RefCell<WindowCapture>>;
    let window_rc = unsafe { &*window_ptr };

    let mut window = window_rc.borrow_mut();
    let id = window.next_raf_id;
    window.next_raf_id += 1;

    window
        .animation_frames
        .push(super::capture::AnimationFrameEntry {
            id,
            callback: callback_global,
        });

    retval.set(v8::Integer::new(scope, id as i32).into());
}

fn cancel_animation_frame(
    _scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let id = args.get(0).int32_value(_scope).unwrap_or(0) as u32;
    if id == 0 {
        return;
    }

    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let window_ptr = external.value() as *const Rc<RefCell<WindowCapture>>;
    let window_rc = unsafe { &*window_ptr };

    let mut window = window_rc.borrow_mut();
    window.animation_frames.retain(|f| f.id != id);
}

fn add_event_listener(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let event_type = args.get(0).to_rust_string_lossy(scope);
    let callback = args.get(1);
    let Ok(callback) = v8::Local::<v8::Function>::try_from(callback) else {
        return;
    };
    let callback_global = v8::Global::new(scope, callback);

    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let registry_ptr = external.value() as *const Rc<NodeRegistry>;
    let registry = unsafe { &*registry_ptr };

    // For now, always register on document (id 0) if called on window/document stub.
    // In a real implementation, we'd check 'this' to get the node id.
    registry.add_event_listener(0, event_type, callback_global);
}

/// `window.dispatchEvent` / `document.dispatchEvent`: fire the document/window
/// listeners (registered under id 0). Without this these were no-op polyfill
/// stubs, so YouTube's document-level listeners (`yt-navigate-finish`, etc.)
/// never ran and the app never navigated past its shell.
fn observe_intersections(
    _scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let registry = unsafe { &*(external.value() as *const Rc<NodeRegistry>) };
    registry.observes_intersections.set(true);
    registry.intersections_checked.set(None);
}

fn observe_resizes(
    _scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let registry = unsafe { &*(external.value() as *const Rc<NodeRegistry>) };
    registry.observes_resizes.set(true);
    registry.resizes_checked.set(None);
}

fn viewport_view(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let registry = unsafe { &*(external.value() as *const Rc<NodeRegistry>) };
    let Some((width, height)) = registry.viewport_size() else {
        return;
    };
    let (x, y) = registry.scroll.get();
    let values = [f64::from(width), f64::from(height), x, y].map(|n| v8::Number::new(scope, n).into());
    retval.set(v8::Array::new_with_elements(scope, &values).into());
}

fn viewport_scroll_to(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let registry = unsafe { &*(external.value() as *const Rc<NodeRegistry>) };
    let x = args.get(0).number_value(scope).unwrap_or(0.0);
    let y = args.get(1).number_value(scope).unwrap_or(0.0);
    registry.scroll_viewport_to(x, y);
}

fn match_media_query(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let registry = unsafe { &*(external.value() as *const Rc<NodeRegistry>) };
    let query = args.get(0).to_rust_string_lossy(scope);
    let (matches, media) = registry.match_media(&query);
    let values = [
        v8::Boolean::new(scope, matches).into(),
        v8_str(scope, &media).into(),
    ];
    retval.set(v8::Array::new_with_elements(scope, &values).into());
}

fn dispatch_event_global(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let event = args.get(0);
    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let registry_ptr = external.value() as *const Rc<NodeRegistry>;
    let registry = unsafe { &*registry_ptr };

    let mut event_type = String::new();
    if let Some(event_obj) = event.to_object(scope) {
        if let Some(t) = event_obj.get(scope, v8_str(scope, "type").into()) {
            event_type = t.to_rust_string_lossy(scope);
        }
        let this = args.this();
        event_obj.set(scope, v8_str(scope, "target").into(), this.into());
        event_obj.set(scope, v8_str(scope, "currentTarget").into(), this.into());
    }

    let this = args.this();
    for listener in registry.get_listeners(0, &event_type) {
        let callback = v8::Local::new(scope, listener);
        let _ = callback.call(scope, this.into(), &[event]);
    }
    retval.set(v8::Boolean::new(scope, true).into());
}

fn get_element_by_id(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let id = args.get(0).to_rust_string_lossy(scope);
    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let doc_data_ptr = external.value() as *const DocumentData;
    let doc_data = unsafe { &*doc_data_ptr };

    let node = query::find_by_id(&doc_data.document, &id);
    if let Some(node) = node {
        let js_node = create_js_node(scope, node, &doc_data.registry, &doc_data.document);
        retval.set(js_node.into());
    } else {
        retval.set(v8::null(scope).into());
    }
}

fn create_element(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let tag = args.get(0).to_rust_string_lossy(scope).to_lowercase();
    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let doc_data_ptr = external.value() as *const DocumentData;
    let doc_data = unsafe { &*doc_data_ptr };

    let is_script = tag == "script";
    let node = Node::element(tag, vec![]);
    if is_script {
        super::script_load::created(&doc_data.registry, &node);
    }
    let js_node = create_js_node(scope, node, &doc_data.registry, &doc_data.document);
    retval.set(js_node.into());
}

fn create_text_node(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let text = args.get(0).to_rust_string_lossy(scope);
    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let doc_data_ptr = external.value() as *const DocumentData;
    let doc_data = unsafe { &*doc_data_ptr };

    let node = Node::text(text);
    let js_node = create_js_node(scope, node, &doc_data.registry, &doc_data.document);
    retval.set(js_node.into());
}

/// `document.createComment(data)` — a real Comment node (`nodeType` 8).
/// Frameworks use comments as insertion markers and check the node type, so
/// this must not be approximated with a text node.
fn create_comment(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let text = args.get(0).to_rust_string_lossy(scope);
    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let doc_data_ptr = external.value() as *const DocumentData;
    let doc_data = unsafe { &*doc_data_ptr };

    let node = Node::comment(text);
    let js_node = create_js_node(scope, node, &doc_data.registry, &doc_data.document);
    retval.set(js_node.into());
}

/// Read a lifecycle callback (`connectedCallback`, …) off a constructor's
/// prototype, returning a global handle if it's a function.
fn read_proto_callback(
    scope: &mut v8::PinScope<'_, '_>,
    proto: v8::Local<'_, v8::Object>,
    name: &str,
) -> Option<v8::Global<v8::Function>> {
    let key = v8_str(scope, name);
    let val = proto.get(scope, key.into())?;
    if val.is_function() {
        let func = v8::Local::<v8::Function>::try_from(val).ok()?;
        Some(v8::Global::new(scope, func))
    } else {
        None
    }
}

/// `__aurora_ce_define_native(name, ctor)` — mirror a `customElements.define`
/// call into the native registry (Phase 1). Reads the constructor's
/// `observedAttributes` and prototype lifecycle callbacks once, at definition
/// time, the way Ladybird's `CustomElementDefinition` captures them.
fn ce_define_native(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let ctor_val = args.get(1);
    if name.is_empty() || !ctor_val.is_function() {
        return;
    }
    let ctor_obj = match v8::Local::<v8::Object>::try_from(ctor_val) {
        Ok(obj) => obj,
        Err(_) => return,
    };
    let constructor = match v8::Local::<v8::Function>::try_from(ctor_val) {
        Ok(func) => v8::Global::new(scope, func),
        Err(_) => return,
    };

    // observedAttributes: a static array on the constructor.
    let mut observed_attributes = std::collections::HashSet::new();
    let observed_key = v8_str(scope, "observedAttributes");
    if let Some(observed_val) = ctor_obj.get(scope, observed_key.into())
        && observed_val.is_array()
            && let Ok(arr) = v8::Local::<v8::Array>::try_from(observed_val) {
                for i in 0..arr.length() {
                    if let Some(item) = arr.get_index(scope, i) {
                        observed_attributes.insert(item.to_rust_string_lossy(scope));
                    }
                }
            }

    // Lifecycle callbacks live on the constructor's prototype.
    let proto_key = v8_str(scope, "prototype");
    let proto = ctor_obj
        .get(scope, proto_key.into())
        .and_then(|p| v8::Local::<v8::Object>::try_from(p).ok());
    let (
        connected,
        disconnected,
        adopted,
        attribute_changed,
        form_associated_callback,
        form_disabled_callback,
        form_reset_callback,
        form_state_restore_callback,
    ) = match proto {
        Some(proto) => (
            read_proto_callback(scope, proto, "connectedCallback"),
            read_proto_callback(scope, proto, "disconnectedCallback"),
            read_proto_callback(scope, proto, "adoptedCallback"),
            read_proto_callback(scope, proto, "attributeChangedCallback"),
            read_proto_callback(scope, proto, "formAssociatedCallback"),
            read_proto_callback(scope, proto, "formDisabledCallback"),
            read_proto_callback(scope, proto, "formResetCallback"),
            read_proto_callback(scope, proto, "formStateRestoreCallback"),
        ),
        None => (None, None, None, None, None, None, None, None),
    };

    let form_associated = ctor_obj
        .get(scope, v8_str(scope, "formAssociated").into())
        .is_some_and(|v| v.is_true());

    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let doc_data = unsafe { &*(external.value() as *const DocumentData) };
    let ce = &doc_data.registry.ce_registry;

    if ce.definition_is_running() {
        throw_dom_exception(
            scope,
            "NotSupportedError",
            "customElements.define was re-entered from a constructor",
        );
        return;
    }
    if let Err(error) = ce.validate_define(scope, &name, &constructor) {
        throw_dom_exception(scope, error.exception_name(), &error.message(&name));
        return;
    }

    ce.set_definition_is_running(true);
    ce.define(super::custom_elements::CeDefinition {
        name: name.clone(),
        constructor,
        connected,
        disconnected,
        adopted,
        attribute_changed,
        observed_attributes,
        form_associated,
        form_associated_callback,
        form_disabled_callback,
        form_reset_callback,
        form_state_restore_callback,
        provisional: ce.bootstrap_phase(),
    });
    ce.set_definition_is_running(false);

    // Settle any whenDefined(name) promises now that the name resolves.
    let resolvers = ce.take_when_defined(&name);
    if !resolvers.is_empty() {
        let ctor_value: v8::Local<v8::Value> = ctor_val;
        for resolver in resolvers {
            let resolver = v8::Local::new(scope, resolver);
            resolver.resolve(scope, ctor_value);
        }
    }
}

use super::dom_exception::throw_dom_exception;

/// Install a document-only method as an own property of the document wrapper.
/// HTML's legacy factory function `new Audio(src)`: an `<audio>` element with
/// `preload="auto"`, whose `prototype` is the intrinsic
/// `HTMLAudioElement.prototype`.
/// <https://html.spec.whatwg.org/multipage/media.html#dom-audio>
fn install_audio_factory<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    registry: &NodeRegistry,
    doc_external: v8::Local<'s, v8::External>,
) {
    let template = v8::FunctionTemplate::builder(construct_audio)
        .data(doc_external.into())
        .length(0)
        .build(scope);
    template.set_class_name(v8_str(scope, "Audio"));
    let function = template.get_function(scope).expect("Audio factory");
    let prototype = registry.interface_prototypes.borrow().get("HTMLAudioElement").map(|p| v8::Local::new(scope, p));
    if let Some(prototype) = prototype {
        let fixed = v8::PropertyAttribute::READ_ONLY
            | v8::PropertyAttribute::DONT_ENUM
            | v8::PropertyAttribute::DONT_DELETE;
        function.define_own_property(scope, v8_str(scope, "prototype").into(), prototype.into(), fixed);
    }
    let global = scope.get_current_context().global(scope);
    global.define_own_property(scope, v8_str(scope, "Audio").into(), function.into(), v8::PropertyAttribute::DONT_ENUM);
}

fn construct_audio(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if !args.is_construct_call() {
        let message = v8_str(scope, "Failed to construct 'Audio': Please use the 'new' operator.");
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return;
    }
    let mut attributes = std::collections::BTreeMap::new();
    attributes.insert("preload".to_string(), "auto".to_string());
    if !args.get(0).is_undefined() {
        let Some(src) = args.get(0).to_string(scope) else { return };
        attributes.insert("src".to_string(), src.to_rust_string_lossy(scope));
    }
    let doc_data: &DocumentData = super::node_create::external_data(args.data());
    let node = Node::element_with_attributes("audio", attributes, vec![]);
    let js_node = create_js_node(scope, node, &doc_data.registry, &doc_data.document);
    retval.set(js_node.into());
}

fn document_method<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    name: &str,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
    data: v8::Local<'s, v8::External>,
) {
    let function = v8::FunctionTemplate::builder(callback)
        .data(data.into())
        .build(scope)
        .get_function(scope)
        .expect("function template yields a function outside of a pending exception");
    document.set(scope, v8_str(scope, name).into(), function.into());
}

/// `__aurora_ce_get_native(name)` — the registered constructor for a name, or
/// `undefined`. Backs `customElements.get`.
fn ce_get_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let doc_data = unsafe { &*(external.value() as *const DocumentData) };
    match doc_data.registry.ce_registry.lookup(&name) {
        Some(definition) => {
            let ctor = v8::Local::new(scope, &definition.constructor);
            retval.set(ctor.into());
        }
        None => retval.set(v8::undefined(scope).into()),
    }
}

/// `__aurora_ce_when_defined_native(name)` — a promise that settles when the
/// name is defined. Resolves immediately if it already is; rejects with a
/// SyntaxError for an invalid name, per spec.
fn ce_when_defined_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let doc_data = unsafe { &*(external.value() as *const DocumentData) };
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return;
    };
    let promise = resolver.get_promise(scope);
    retval.set(promise.into());

    if !super::custom_elements::is_valid_custom_element_name(&name) {
        if let Some(error) =
            super::dom_exception::create(scope, "SyntaxError", "not a valid custom element name")
        {
            resolver.reject(scope, error);
        }
        return;
    }
    match doc_data.registry.ce_registry.lookup(&name) {
        Some(definition) => {
            let ctor = v8::Local::new(scope, &definition.constructor);
            resolver.resolve(scope, ctor.into());
        }
        None => {
            let global = v8::Global::new(scope, resolver);
            doc_data
                .registry
                .ce_registry
                .push_when_defined(&name, global);
        }
    }
}

/// `__aurora_ce_construction_stack_top_native()` — the element the running
/// constructor should adopt, or `null` when the constructor was called
/// directly rather than through an upgrade. This is what replaces the JS
/// shim's own `upgradeStack`.
fn ce_construction_stack_top_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let doc_data = unsafe { &*(external.value() as *const DocumentData) };
    match doc_data.registry.ce_registry.construction_stack_top() {
        Some(id) => match doc_data.registry.lookup_js_wrapper(scope, id) {
            Some(wrapper) => retval.set(wrapper.into()),
            None => retval.set(v8::null(scope).into()),
        },
        None => retval.set(v8::null(scope).into()),
    }
}

/// `__aurora_ce_state_native(el)` — the element's custom element state as a
/// string. Backs the `:defined` selector and tests.
fn ce_state_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let doc_data = unsafe { &*(external.value() as *const DocumentData) };
    let state = match js_value_to_node(scope, args.get(0), &doc_data.registry) {
        Some(node) => {
            let id = doc_data.registry.register(node.clone());
            let tracked = doc_data.registry.ce_registry.element_state(id);
            // An element that has never been through the insertion path has no
            // recorded state; its name still determines whether it could ever
            // be customized.
            let name = match &*node.borrow() {
                Node::Element(el) => el.tag_name.clone(),
                _ => String::new(),
            };
            if matches!(tracked, super::custom_elements::CeState::Undefined)
                && !super::custom_elements::is_valid_custom_element_name(&name)
            {
                super::custom_elements::CeState::Uncustomized
            } else {
                tracked
            }
        }
        None => super::custom_elements::CeState::Undefined,
    };
    let text = match state {
        super::custom_elements::CeState::Undefined => "undefined",
        super::custom_elements::CeState::Uncustomized => "uncustomized",
        super::custom_elements::CeState::Precustomized => "precustomized",
        super::custom_elements::CeState::Custom => "custom",
        super::custom_elements::CeState::Failed => "failed",
    };
    retval.set(v8_str(scope, text).into());
}

/// `__aurora_ce_upgrade_now_native__(el)` — synchronously run "upgrade an
/// element" for a single element. Stage 3 of the custom-element migration:
/// the JS shim's `tryUpgrade` no longer does its own prototype swap and
/// ES5-adapter/class-style constructor replay — it schedules (handling all
/// of YouTube's Polymer-specific timing: pending-definition tracking,
/// deferred-during-stamping upgrades, the connect retry ladder), and this is
/// what it calls to actually construct. Differs from `try_upgrade_element`
/// (the insertion path's entry point) by running
/// `run_upgrade_constructor` immediately instead of enqueueing a reaction to
/// run at the next drain — required because a synchronous
/// `document.createElement` of an already-defined name must return a fully
/// constructed element, not one that upgrades on a later microtask. Returns
/// whether an upgrade was attempted.
fn ce_upgrade_now_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let doc_data = unsafe { &*(external.value() as *const DocumentData) };
    let attempted = match js_value_to_node(scope, args.get(0), &doc_data.registry) {
        Some(node) => super::custom_elements::upgrade_element_now(scope, &doc_data.registry, &node),
        None => false,
    };
    retval.set(v8::Boolean::new(scope, attempted).into());
}

/// `__aurora_ce_is_defined_native(name)` — whether a tag name has a native
/// definition. Lets JS and tests consult native registry state.
fn ce_is_defined_native(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let doc_data = unsafe { &*(external.value() as *const DocumentData) };
    let defined = doc_data.registry.ce_registry.is_defined(&name);
    retval.set(v8::Boolean::new(scope, defined).into());
}

fn js_value_to_node<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    val: v8::Local<'s, v8::Value>,
    registry: &NodeRegistry,
) -> Option<NodePtr> {
    if !val.is_object() {
        return None;
    }
    let obj = val.to_object(scope)?;
    let key = v8_str(scope, "__aurora_node_id");
    let id_val = obj.get(scope, key.into())?;
    if id_val.is_int32() {
        let id = id_val.int32_value(scope)? as u32;
        return registry.lookup(id);
    }
    let blitz_key = v8_str(scope, "__aurora_blitz_node_id");
    let blitz_id_val = obj.get(scope, blitz_key.into())?;
    if !blitz_id_val.is_big_int() {
        return None;
    }
    let blitz_id = blitz_id_val.to_big_int(scope)?.u64_value().0;
    registry.dom_node_for_blitz_id(blitz_dom::NodeId::from_u64(blitz_id))
}

/// `__aurora_ce_has_pending_connected_reaction_native(el)` — whether the
/// native reaction queue already holds a (not-yet-drained) `connectedCallback`
/// reaction for `el`. The JS shim's upgrade path (`connectUpgraded` in
/// custom_elements.js) calls this to decide whether it still needs to invoke
/// `connectedCallback` itself: when a real native mutation (e.g.
/// `appendChild`) already enqueued the reaction, JS must not fire it again;
/// when none is queued (an out-of-band upgrade, like Aurora's
/// detached-ShadyDOM-fragment composition), JS falls back to calling it
/// directly.
fn ce_has_pending_connected_reaction_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let doc_data = unsafe { &*(external.value() as *const DocumentData) };
    let pending = match js_value_to_node(scope, args.get(0), &doc_data.registry) {
        Some(node) => {
            let id = doc_data.registry.register(node);
            doc_data
                .registry
                .ce_registry
                .has_pending_connected_reaction(id)
        }
        None => false,
    };
    retval.set(v8::Boolean::new(scope, pending).into());
}

/// `__aurora_ce_upgrade_candidates_native(root)` — collect the elements in a
/// subtree that JS should consider for `customElements.upgrade(root)`. The JS
/// shim still executes constructors and lifecycle hooks; Rust now owns the
/// subtree walk, which is the native half of upgrade discovery.
fn ce_upgrade_candidates_native<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    mut retval: v8::ReturnValue,
) {
    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let doc_data = unsafe { &*(external.value() as *const DocumentData) };
    let Some(root) = js_value_to_node(scope, args.get(0), &doc_data.registry) else {
        retval.set(v8::Array::new(scope, 0).into());
        return;
    };

    let candidates = query::query_all(&root, "*", &root);
    let include_root = matches!(&*root.borrow(), Node::Element(_));
    let total = candidates.len() + usize::from(include_root);
    let array = v8::Array::new(scope, total as i32);
    let mut index = 0u32;
    if include_root {
        let js_root = create_js_node(scope, root.clone(), &doc_data.registry, &doc_data.document);
        array.set_index(scope, index, js_root.into());
        index += 1;
    }
    for node in candidates {
        let js_node = create_js_node(scope, node, &doc_data.registry, &doc_data.document);
        array.set_index(scope, index, js_node.into());
        index += 1;
    }
    retval.set(array.into());
}

/// `document.elementFromPoint(x, y)` — hit-tests the Blitz layout (Phase 8.2
/// follow-up). Returns the wrapper for the deepest element at the point, or
/// `null` when there is no render document or nothing is hit.
fn element_from_point(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let x = args.get(0).number_value(scope).unwrap_or(f64::NAN) as f32;
    let y = args.get(1).number_value(scope).unwrap_or(f64::NAN) as f32;
    let data = args.data();
    let external = v8::Local::<v8::External>::try_from(data)
        .expect("callback data is always the External we installed");
    let doc_data_ptr = external.value() as *const DocumentData;
    let doc_data = unsafe { &*doc_data_ptr };

    let hit = if x.is_finite() && y.is_finite() {
        doc_data.registry.hit_test(x, y)
    } else {
        None
    };
    match hit {
        Some(node) => {
            let js_node = create_js_node(scope, node, &doc_data.registry, &doc_data.document);
            retval.set(js_node.into());
        }
        None => retval.set(v8::null(scope).into()),
    }
}

fn atob(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(str_val) = args.get(0).to_string(scope) else {
        return;
    };
    let s = str_val.to_rust_string_lossy(scope);
    let Some(decoded) = base64_decode_bytes(&s) else {
        super::dom_exception::throw_dom_exception(
            scope,
            "InvalidCharacterError",
            "Failed to execute 'atob': The string to be decoded is not correctly encoded.",
        );
        return;
    };
    if let Some(js_str) =
        v8::String::new_from_one_byte(scope, &decoded, v8::NewStringType::Normal)
    {
        retval.set(js_str.into());
    }
}

fn btoa(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(str_val) = args.get(0).to_string(scope) else {
        return;
    };
    let s = str_val.to_rust_string_lossy(scope);
    let mut raw = Vec::with_capacity(s.len());
    for ch in s.chars() {
        let code = ch as u32;
        if code > 0xFF {
            super::dom_exception::throw_dom_exception(
                scope,
                "InvalidCharacterError",
                "Failed to execute 'btoa': The string to be encoded contains characters outside of the Latin1 range.",
            );
            return;
        }
        raw.push(code as u8);
    }
    let encoded = base64_encode(&raw);
    retval.set(v8_str(scope, &encoded).into());
}

// write_header, read_header.
use v8::{ValueDeserializerHelper as _, ValueSerializerHelper as _};

fn structured_clone(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    // <https://html.spec.whatwg.org/multipage/structured-data.html#dom-structuredclone>:
    // StructuredSerialize then StructuredDeserialize, which V8's
    // ValueSerializer implements. Functions, symbols and platform objects
    // (wrappers have internal fields, so they are host objects) throw
    // DataCloneError. The `transfer` option is not supported.
    let Some(data) = structured_serialize(scope, args.get(0)) else { return };
    if let Some(clone) = structured_deserialize(scope, &data) {
        retval.set(clone);
    }
}

/// <https://html.spec.whatwg.org/multipage/structured-data.html#structuredserialize>;
/// `None` with a `DataCloneError` pending.
pub(super) fn structured_serialize(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<v8::Value>) -> Option<Vec<u8>> {
    let context = scope.get_current_context();
    let serializer = v8::ValueSerializer::new(scope, Box::new(StructuredClone));
    serializer.write_header();
    (serializer.write_value(context, value) == Some(true)).then(|| serializer.release())
}

/// <https://html.spec.whatwg.org/multipage/structured-data.html#structureddeserialize>
/// of what [`structured_serialize`] produced.
pub(super) fn structured_deserialize<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    data: &[u8],
) -> Option<v8::Local<'s, v8::Value>> {
    let context = scope.get_current_context();
    let deserializer = v8::ValueDeserializer::new(scope, Box::new(StructuredClone), data);
    if deserializer.read_header(context) != Some(true) {
        return None;
    }
    deserializer.read_value(context)
}

struct StructuredClone;

impl v8::ValueSerializerImpl for StructuredClone {
    fn throw_data_clone_error<'s>(&self, scope: &mut v8::PinScope<'s, '_>, message: v8::Local<'s, v8::String>) {
        let message = message.to_rust_string_lossy(scope);
        super::dom_exception::throw_dom_exception(scope, "DataCloneError", &message);
    }

    /// Platform objects without serialization steps (nodes, events, ...).
    fn write_host_object<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        _object: v8::Local<'s, v8::Object>,
        _serializer: &dyn v8::ValueSerializerHelper,
    ) -> Option<bool> {
        super::dom_exception::throw_dom_exception(scope, "DataCloneError", "This object could not be cloned.");
        None
    }
}

impl v8::ValueDeserializerImpl for StructuredClone {}

fn noop_callback(
    _scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
}

fn aurora_fetch_sync(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let method = args.get(1).to_rust_string_lossy(scope);
    let body = request_body(scope, args.get(2));
    let encoded_headers = args.get(3).to_rust_string_lossy(scope);
    let request_headers: Vec<(String, String)> =
        url::form_urlencoded::parse(encoded_headers.as_bytes())
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
    let body_arg = body.as_deref();
    let debug_net = youtube_network_debug_enabled();

    if debug_net {
        log::info!(
            target: "aurora::net",
            "[NET] JS {method} {url} body={}B headers={}",
            body.as_ref().map_or(0, Vec::len),
            request_headers.len()
        );
    }
    let (doc_url, capabilities) = v8::Local::<v8::External>::try_from(args.data())
        .ok()
        .map(|external| {
            let tasks = unsafe { &*(external.value() as *const Rc<RefCell<NetworkTasks>>) };
            let tasks = tasks.borrow();
            (
                tasks.document_url(),
                tasks.registry.capabilities.borrow().clone(),
            )
        })
        .unwrap_or_else(|| (None, crate::identity::Capabilities::sandboxed()));
    let result = crate::fetch::http::fetch_response_with_capabilities(
        &url,
        &method,
        body_arg,
        &request_headers,
        doc_url.as_deref(),
        &capabilities,
    )
    .map_err(|error| error.to_string());
    if debug_net {
        match &result {
            Ok(response) => log::info!(
                target: "aurora::net",
                "[NET] JS {method} {url} -> {} {}B",
                response.status,
                response.body.len()
            ),
            Err(error) => {
                log::info!(target: "aurora::net", "[NET] JS {method} {url} -> error {error}")
            }
        }
    }
    set_fetch_result(scope, &mut retval, result);
}

fn aurora_fetch_start(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let url = args.get(0).to_rust_string_lossy(scope);
    let method = args.get(1).to_rust_string_lossy(scope);
    let body = request_body(scope, args.get(2));
    let headers = args.get(3).to_rust_string_lossy(scope);
    let headers = url::form_urlencoded::parse(headers.as_bytes())
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();

    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let tasks = unsafe { &*(external.value() as *const Rc<RefCell<NetworkTasks>>) };
    let id = tasks.borrow_mut().start(url, method, body, headers);
    retval.set(v8::Integer::new(scope, id as i32).into());
}

/// The bytes of a request body handed over by the fetch/XHR bindings: a
/// `BufferSource` is sent as is (YouTube posts gzip-compressed
/// `Uint8Array`s), anything else as the UTF-8 of its string. `null`,
/// `undefined` and `""` mean no body.
fn request_body(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<v8::Value>) -> Option<Vec<u8>> {
    if value.is_null_or_undefined() {
        return None;
    }
    let bytes = super::text_encoding::buffer_source_bytes(value)
        .unwrap_or_else(|| value.to_rust_string_lossy(scope).into_bytes());
    (!bytes.is_empty()).then_some(bytes)
}

fn aurora_fetch_poll(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let tasks = unsafe { &*(external.value() as *const Rc<RefCell<NetworkTasks>>) };
    let polled = tasks.borrow_mut().poll(id);
    match polled {
        Some(crate::fetch::http::PollHead::Complete(result)) => {
            set_fetch_result(scope, &mut retval, result)
        }
        Some(crate::fetch::http::PollHead::Streaming(head)) => {
            let obj = v8::Object::new(scope);
            let mut headers = url::form_urlencoded::Serializer::new(String::new());
            for (name, value) in &head.headers {
                headers.append_pair(name, value);
            }
            let headers = headers.finish();
            obj.set(scope, v8_str(scope, "ok").into(), v8::Boolean::new(scope, true).into());
            obj.set(scope, v8_str(scope, "streaming").into(), v8::Boolean::new(scope, true).into());
            obj.set(scope, v8_str(scope, "id").into(), v8::Integer::new_from_unsigned(scope, id).into());
            obj.set(scope, v8_str(scope, "status").into(), v8::Integer::new(scope, head.status.into()).into());
            obj.set(scope, v8_str(scope, "statusText").into(), v8_str(scope, &head.status_text).into());
            obj.set(scope, v8_str(scope, "headers").into(), v8_str(scope, &headers).into());
            retval.set(obj.into());
        }
        None => retval.set(v8::null(scope).into()),
    }
}

fn aurora_fetch_read(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let tasks = unsafe { &*(external.value() as *const Rc<RefCell<NetworkTasks>>) };
    let chunk = tasks.borrow_mut().read_chunk(id);
    match chunk {
        Some(crate::fetch::http::StreamChunk::Bytes(bytes)) => {
            let obj = v8::Object::new(scope);
            let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
            let ab = v8::ArrayBuffer::with_backing_store(scope, &store);
            obj.set(scope, v8_str(scope, "done").into(), v8::Boolean::new(scope, false).into());
            obj.set(scope, v8_str(scope, "bytes").into(), ab.into());
            retval.set(obj.into());
        }
        Some(crate::fetch::http::StreamChunk::Done) => {
            let obj = v8::Object::new(scope);
            obj.set(scope, v8_str(scope, "done").into(), v8::Boolean::new(scope, true).into());
            retval.set(obj.into());
        }
        Some(crate::fetch::http::StreamChunk::Error(err)) => {
            let obj = v8::Object::new(scope);
            obj.set(scope, v8_str(scope, "error").into(), v8_str(scope, &err).into());
            retval.set(obj.into());
        }
        None => retval.set(v8::null(scope).into()),
    }
}

fn aurora_fetch_abort(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let id = args.get(0).uint32_value(scope).unwrap_or(0);
    let external = v8::Local::<v8::External>::try_from(args.data())
        .expect("callback data is always the External we installed");
    let tasks = unsafe { &*(external.value() as *const Rc<RefCell<NetworkTasks>>) };
    tasks.borrow_mut().abort(id);
}

fn set_fetch_result(
    scope: &mut v8::PinScope<'_, '_>,
    retval: &mut v8::ReturnValue,
    result: NetworkTaskResult,
) {
    let obj = v8::Object::new(scope);
    match result {
        Ok(response) => {
            let store = v8::ArrayBuffer::new_backing_store_from_vec(response.body).make_shared();
            let body_bytes = v8::ArrayBuffer::with_backing_store(scope, &store);
            let mut headers = url::form_urlencoded::Serializer::new(String::new());
            for (name, value) in &response.headers {
                headers.append_pair(name, value);
            }
            let headers = headers.finish();
            obj.set(
                scope,
                v8_str(scope, "ok").into(),
                v8::Boolean::new(scope, true).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "status").into(),
                v8::Integer::new(scope, response.status.into()).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "statusText").into(),
                v8_str(scope, &response.status_text).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "bodyBytes").into(),
                body_bytes.into(),
            );
            obj.set(
                scope,
                v8_str(scope, "headers").into(),
                v8_str(scope, &headers).into(),
            );
        }
        Err(error) => {
            obj.set(
                scope,
                v8_str(scope, "ok").into(),
                v8::Boolean::new(scope, false).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "status").into(),
                v8::Integer::new(scope, 0).into(),
            );
            obj.set(
                scope,
                v8_str(scope, "body").into(),
                v8_str(scope, "").into(),
            );
            obj.set(
                scope,
                v8_str(scope, "error").into(),
                v8_str(scope, &error).into(),
            );
        }
    }
    retval.set(obj.into());
}

// Base64 utilities shared with the JS environment.
fn base64_encode(input: &[u8]) -> String {
    const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(CHARS[((n >> 18) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 12) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 6) & 0x3f) as usize] as char);
        out.push(CHARS[(n & 0x3f) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(CHARS[((n >> 18) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 12) & 0x3f) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(CHARS[((n >> 18) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 12) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 6) & 0x3f) as usize] as char);
        out.push('=');
    }
    out
}

/// WHATWG Infra forgiving-base64 decode returning raw Latin-1 bytes (`0x00..=0xFF`).
/// <https://infra.spec.whatwg.org/#forgiving-base64-decode>
fn base64_decode_bytes(input: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut bytes: Vec<u8> = Vec::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\t' | '\n' | '\x0c' | '\r' | ' ') {
            continue;
        }
        let code = ch as u32;
        if code > 0x7F {
            return None;
        }
        bytes.push(code as u8);
    }
    if bytes.len() % 4 == 0 {
        if bytes.ends_with(b"==") {
            bytes.truncate(bytes.len() - 2);
        } else if bytes.ends_with(b"=") {
            bytes.truncate(bytes.len() - 1);
        }
    }
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let (chunks, remainder) = bytes.as_chunks::<4>();
    for chunk in chunks {
        let a = val(chunk[0])? as u32;
        let b = val(chunk[1])? as u32;
        let c = val(chunk[2])? as u32;
        let d = val(chunk[3])? as u32;
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
    }
    match remainder {
        [] => {}
        [c0, c1] => {
            let a = val(*c0)? as u32;
            let b = val(*c1)? as u32;
            let n = (a << 18) | (b << 12);
            out.push(((n >> 16) & 0xff) as u8);
        }
        [c0, c1, c2] => {
            let a = val(*c0)? as u32;
            let b = val(*c1)? as u32;
            let c = val(*c2)? as u32;
            let n = (a << 18) | (b << 12) | (c << 6);
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
        }
        _ => return None,
    }
    Some(out)
}

/// Compile and run a script, returning its completion value stringified.
pub(super) fn compile_and_run(
    scope: &mut v8::PinnedRef<'_, v8::TryCatch<v8::HandleScope>>,
    source: &str,
) -> Result<String, String> {
    let code = v8::String::new(scope, source)
        .ok_or_else(|| "script source exceeds V8 string limits".to_string())?;
    let Some(script) = v8::Script::compile(scope, code, None) else {
        return Err(exception_message(scope, "compile error"));
    };
    match script.run(scope) {
        Some(value) => Ok(value.to_rust_string_lossy(scope)),
        None => Err(exception_message(scope, "uncaught exception")),
    }
}

fn exception_message(
    scope: &mut v8::PinnedRef<'_, v8::TryCatch<v8::HandleScope>>,
    fallback: &str,
) -> String {
    let message = scope
        .exception()
        .map(|exc| exc.to_rust_string_lossy(scope))
        .unwrap_or_else(|| fallback.to_string());
    match scope.stack_trace() {
        Some(stack) => format!("{message}\n{}", stack.to_rust_string_lossy(scope)),
        None => message,
    }
}

impl crate::js_engine::JsRuntime for V8Runtime {
    fn execute(&mut self, script: &str) -> Result<(), String> {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        compile_and_run(scope, script).map(|_| ())
    }

    fn set_current_script(&mut self, _script: Option<&NodePtr>) {}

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
    fn take_needs_reflow(&mut self) -> bool {
        self.registry.take_needs_reflow()
    }

    fn take_snapshot_rebuild_reason(&mut self) -> Option<SnapshotRebuildReason> {
        self.registry.take_snapshot_rebuild_reason()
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

    fn perform_paint(&mut self) -> bool {
        // Paint acknowledge phase
        true
    }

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
                        .push(super::capture::TimerEntry {
                            id: entry.id,
                            callback: v8::Global::new(scope, callback),
                            deadline: now + interval,
                            interval: Some(interval),
                        });
                }
            }
        }

        if self.has_animation_frame_callbacks() {
            let _ = self.drain_animation_frame_callbacks(now);
        }

        true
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
        let name = v8_str(scope, "__aurora_exit_fullscreen_from_window__");
        if let Some(val) = global.get(scope, name.into())
            && let Ok(func) = v8::Local::<v8::Function>::try_from(val)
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
        let name = v8_str(scope, "__aurora_trigger_media_action__");
        let Some(val) = global.get(scope, name.into()) else {
            return false;
        };
        let Ok(func) = v8::Local::<v8::Function>::try_from(val) else {
            return false;
        };
        let arg = v8_str(scope, action);
        let res = func.call(scope, global.into(), &[arg.into()]);
        scope.perform_microtask_checkpoint();
        res.is_some_and(|v| v.boolean_value(scope))
    }

    fn has_pending_loads(&self) -> bool {
        super::image_load::has_pending(&self.registry)
            || super::link_load::has_pending(&self.registry)
            || super::script_load::has_pending(&self.registry)
            || super::media_source::has_pending_decodes(&self.registry)
    }

    fn has_active_media(&self) -> bool {
        super::media_source::has_active_players(&self.registry)
    }

    fn advance_media(&mut self, now: Instant) -> bool {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        super::media_source::advance_players(scope, &self.registry, now)
    }

    fn deliver_mutation_records(&mut self) -> bool {
        // Custom-element reactions are microtasks too; drain them first since a
        // `connectedCallback` can mutate the DOM and queue MutationObserver
        // records that should be delivered in the same checkpoint.
        let reactions = self.drain_custom_element_reactions();
        if !super::mutation_observer::has_pending(&self.registry) {
            return reactions;
        }
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        super::mutation_observer::deliver(scope, &self.registry) || reactions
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

    fn dispatch_event(&mut self, _node: &NodePtr, _event_type: &str) -> bool {
        // TODO: Full event dispatch
        false
    }

    fn dispatch_click(&mut self, node: &NodePtr, client_x: f32, client_y: f32) -> bool {
        self.call_ui_hook("__aurora_dispatch_click__", node, &[client_x as f64, client_y as f64])
    }

    fn dispatch_mouse_down(&mut self, node: &NodePtr, client_x: f32, client_y: f32, modifiers: u32) -> bool {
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
        let key = v8_str(scope, "__aurora_dispatch_mouse_up__");
        let Some(hook) = global
            .get(scope, key.into())
            .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        else {
            return false;
        };
        let release_js = create_js_node(scope, release_node.clone(), &self.registry, &self.document);
        let click_js: v8::Local<v8::Value> = match click_node {
            Some(node) => create_js_node(scope, node.clone(), &self.registry, &self.document).into(),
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

    fn take_pending_navigation(&mut self) -> Option<String> {
        self.registry.pending_navigation.borrow_mut().take()
    }

    fn document_url(&self) -> Option<String> {
        let url = super::location::url(&self.registry);
        (url.as_str() != "about:blank").then(|| url.into())
    }

    fn take_pending_traversal(&mut self) -> Option<i32> {
        self.registry.history.borrow_mut().take_pending_traversal()
    }

    fn session_history_position(&mut self) -> Option<(String, usize)> {
        let url = super::location::url(&self.registry).to_string();
        Some((url, self.registry.history.borrow().after()))
    }

    fn set_session_history_around(&mut self, before: usize, after: usize) {
        self.registry.history.borrow_mut().set_around(before, after);
    }

    fn history_go(&mut self, delta: i32) -> bool {
        super::history::traverse_by(&self.registry, delta);
        true
    }

    fn set_document_url(&mut self, url: &str) {
        if let Ok(url) = url::Url::parse(url) {
            super::history::set_current_url(&self.registry, url);
        }
    }

    fn dispatch_key(&mut self, key: &crate::js_engine::KeyInput) -> crate::js_engine::KeyOutcome {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let global = scope.get_current_context().global(scope);
        let name = v8_str(scope, "__aurora_dispatch_key__");
        let Some(hook) = global
            .get(scope, name.into())
            .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        else {
            return crate::js_engine::KeyOutcome::default();
        };
        let modifiers = (key.shift as u32) | (key.ctrl as u32) << 1 | (key.alt as u32) << 2 | (key.meta as u32) << 3;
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
        crate::js_engine::KeyOutcome { default_prevented: flags & 1 != 0, editable_target: flags & 2 != 0 }
    }

    fn fire_dom_content_loaded(&mut self) {
        self.run_js_quiet("document.readyState = 'interactive';");
        self.fire_lifecycle_event("DOMContentLoaded");
    }

    fn fire_load(&mut self) {
        self.run_js_quiet("document.readyState = 'complete';");
        self.fire_lifecycle_event("load");
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.window.borrow().timers.iter().map(|t| t.deadline).min()
    }
    fn has_animation_frame_callbacks(&self) -> bool {
        !self.window.borrow().animation_frames.is_empty()
    }
    fn has_ready_work(&self, now: Instant) -> bool {
        self.has_animation_frame_callbacks()
            || super::mutation_observer::has_pending(&self.registry)
            || super::image_load::has_finished(&self.registry)
            || super::link_load::has_finished(&self.registry)
            || super::script_load::has_ready(&self.registry)
            || self.registry.history.borrow().has_tasks()
            || self.next_deadline().map(|d| d <= now).unwrap_or(false)
    }
}
