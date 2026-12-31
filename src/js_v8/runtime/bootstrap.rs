use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use crate::dom::NodePtr;

use super::super::capture::WindowCapture;
use super::super::registry::NodeRegistry;
use super::super::worker;
use super::globals::install_globals;
use super::inbox::Inbox;
use super::network::NetworkTasks;
use super::polyfills;
use super::{V8Runtime, compile_and_run, ensure_platform};

impl V8Runtime {
    pub(crate) fn with_profile(
        document: NodePtr,
        render_document: Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>,
        capabilities: crate::identity::Capabilities,
        profile: crate::fetch::profile::ProfileContext,
    ) -> Self {
        let registry = NodeRegistry::with_profile(profile);
        *registry.capabilities.borrow_mut() = capabilities;
        registry.set_render_document(render_document);
        Self::start(document, registry, Default::default(), None)
    }

    /// The engine of a worker, whose tasks come through `inbox`. `registry`
    /// knows what the worker may do and where it is from.
    pub(in crate::js_v8) fn for_worker(
        registry: NodeRegistry,
        inbox: Arc<Inbox>,
        parent: worker::Parent,
    ) -> Self {
        let document = crate::dom::Node::document(Vec::new());
        Self::start(document, registry, inbox, Some(parent))
    }

    fn start(
        document: NodePtr,
        registry: NodeRegistry,
        inbox: Arc<Inbox>,
        parent: Option<worker::Parent>,
    ) -> Self {
        ensure_platform();
        let is_worker = parent.is_some();
        let mut isolate = v8::Isolate::new(v8::CreateParams::default());
        let inbox = super::inbox::Registered::new(&isolate, inbox);
        isolate.set_promise_reject_callback(super::rejections::track);
        isolate.add_message_listener(super::script_errors::on_message);
        isolate.set_capture_stack_trace_for_uncaught_exceptions(true, 20);
        let window = Rc::new(RefCell::new(WindowCapture::new()));
        let registry = Rc::new(registry);
        let network_tasks = Rc::new(RefCell::new(NetworkTasks::new(registry.clone())));
        // Make the document reachable from the registry (used by e.g.
        // MutationObserver record construction, which only has the registry).
        *registry.document.borrow_mut() = Some(document.clone());

        let context = {
            v8::scope!(let scope, &mut isolate);

            let context = match parent {
                None => super::frame_properties::new_context(scope),
                Some(_) => v8::Context::new(scope, Default::default()),
            };
            let scope = &mut v8::ContextScope::new(scope, context);

            match parent {
                None => initialize_window(scope, &document, &registry, &window, &network_tasks),
                Some(parent) => worker::initialize(scope, parent, |scope| {
                    install_platform(scope, &document, &registry, &window, &network_tasks);
                }),
            }
            v8::Global::new(scope, context)
        };
        if !is_worker {
            // V8's housekeeping after all that isn't the page's work. A worker
            // may have messages already, which its script has to hear.
            inbox.run(&mut isolate, &context, None);
        }
        // Leave the isolate un-entered at rest; every V8-touching method
        // re-enters it via `entered()`. See `EnteredIsolate`.
        unsafe { isolate.exit() };
        Self {
            isolate,
            inbox,
            context,
            window,
            network_tasks,
            registry,
            document,
        }
    }
}

/// Install the same bindings and bootstrap scripts in every Window realm.
pub(super) fn initialize_window(
    scope: &mut v8::PinScope<'_, '_>,
    document: &NodePtr,
    registry: &Rc<NodeRegistry>,
    window: &Rc<RefCell<WindowCapture>>,
    network_tasks: &Rc<RefCell<NetworkTasks>>,
) {
    let global = scope.get_current_context().global(scope);
    install_platform(scope, document, registry, window, network_tasks);
    super::super::window_members::finish(scope, global);
    super::frame_properties::install_length(scope, global);
    super::frames::connected(registry, std::slice::from_ref(document));
    registry
        .parsed_frames
        .borrow_mut()
        .extend(registry.pending_frames.borrow().iter().copied());
    super::parser_frames::hold(registry, document);
}

/// What windows and workers have in common, and what only a window keeps.
fn install_platform(
    scope: &mut v8::PinScope<'_, '_>,
    document: &NodePtr,
    registry: &Rc<NodeRegistry>,
    window: &Rc<RefCell<WindowCapture>>,
    network_tasks: &Rc<RefCell<NetworkTasks>>,
) {
    let context = scope.get_current_context();
    // Context-owned native state: dropped automatically when the
    // context/isolate tears down (and explicitly released in `Drop`).
    context.set_slot(registry.clone());
    context.set_slot(window.clone());
    context.set_slot(network_tasks.clone());
    context.set_slot(Rc::new(super::rejections::Rejections::default()));
    context.set_slot(Rc::new(super::script_errors::Reporting::default()));

    super::super::internals::install(scope, context);
    super::super::function_source::install(scope, context);
    let global = context.global(scope);
    install_globals(scope, global, document, registry, window);
    run_bootstrap_scripts(scope, registry);
}

fn run_bootstrap_scripts<'s>(scope: &mut v8::PinScope<'s, '_>, registry: &NodeRegistry) {
    v8::tc_scope!(let scope, scope);

    super::network::headers::install(scope);
    if let Err(e) = super::super::internals::run_script(scope, polyfills::NETWORKING_JS) {
        log::warn!(target: "aurora::js", "[JS] bootstrap networking failed: {e}");
    }
    super::network::members::install(scope);

    // V8-specific base/post shims plus shared polyfills. Order matters: v8_base adds
    // EventTarget members/queueMicrotask that event_constructors and
    // custom_elements build on; v8_post wires document-dependent
    // pieces and primes the custom-element registry.
    let bootstrap_blocks: [(&str, &str); 4] = [
        ("v8-base", polyfills::V8_BASE_JS),
        ("event-constructors", polyfills::EVENT_CONSTRUCTORS_JS),
        ("trusted-types", polyfills::TRUSTED_TYPES_JS),
        ("custom-elements", polyfills::CUSTOM_ELEMENTS_JS),
    ];
    registry.ce_registry.set_bootstrap_phase(true);
    for (label, source) in bootstrap_blocks {
        if let Err(e) = super::super::internals::run_script(scope, source) {
            log::warn!(target: "aurora::js", "[JS] bootstrap {label} failed: {e}");
        }
    }
    super::network::request::install(scope);
    super::super::event_init::install(scope);
    super::message_ports::install(scope);
    worker::install(scope);
    super::super::media_element::install(scope);
    super::super::media_source::install(scope);
    if let Err(e) = super::super::internals::run_script(scope, polyfills::V8_POST_JS) {
        log::warn!(target: "aurora::js", "[JS] bootstrap v8-post failed: {e}");
    }
    registry.ce_registry.set_bootstrap_phase(false);
    super::super::function_shape::normalize(scope);

    if crate::fetch::replay::start_time_ms().is_some() {
        let clock_ms = v8::FunctionTemplate::new(scope, super::super::determinism::clock_ms)
            .get_function(scope)
            .expect("function template yields a function outside of a pending exception");
        super::super::internals::set(scope, "__aurora_clock_ms", clock_ms.into());
    }
    if let Some(start_ms) = crate::fetch::replay::start_time_ms()
        && let Err(e) = super::super::internals::run_script(
            scope,
            &super::super::determinism::pin_date_script(start_ms),
        )
    {
        log::warn!(target: "aurora::js", "[JS] pinning Date for replay failed: {e}");
    }

    if matches!(
        std::env::var("AURORA_DEBUG_YOUTUBE").as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
    ) {
        let _ =
            super::super::internals::run_script(scope, "__aurora.__aurora_debug_youtube__ = true;");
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
        let _ = super::super::internals::run_script(scope, "__aurora.__aurora_ce_trace__ = true;");
        if let Ok(filter) = std::env::var("AURORA_TRACE_CE_FILTER") {
            let list = filter
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| format!("{s:?}"))
                .collect::<Vec<_>>()
                .join(",");
            let _ = super::super::internals::run_script(
                scope,
                &format!("__aurora.__aurora_ce_trace_filter__ = [{list}];"),
            );
        }
    }
}
