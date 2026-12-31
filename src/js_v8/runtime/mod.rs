mod bootstrap;
mod callbacks;
mod ce_interface;
pub(super) use ce_interface::type_error;
mod custom_elements;
mod encoding;
mod event_loop;
mod fetch_bridge;
pub(super) mod frame_navigation;
pub(super) mod frame_policy;
pub(super) mod frame_properties;
pub(super) mod frame_scripts;
pub(super) mod frames;
mod globals;
mod hooks;
mod host_traits;
pub(super) mod inbox;
pub(super) mod message_ports;
pub(super) mod messages;
mod network;
pub(super) mod parser_frames;
mod pointer_move;
mod polyfills;
mod rejections;
pub(super) mod scoped_elements;
pub(super) mod script_errors;
mod timers;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Once;

use crate::dom::NodePtr;

use super::capture::WindowCapture;
use super::registry::NodeRegistry;

pub(super) use encoding::{structured_deserialize, structured_serialize};
pub(super) use network::NetworkTasks;

// V8 allows exactly one platform per process, initialized before the first
// isolate and never torn down. V8 tolerates the platform living for the process.
static V8_INIT: Once = Once::new();

fn ensure_platform() {
    V8_INIT.call_once(|| {
        if let Some(flags) = super::determinism::v8_flags() {
            v8::V8::set_flags_from_string(&flags);
        }
        // Unprotected: other threads have engines too.
        let platform = v8::new_custom_platform(0, false, true, inbox::Platform).make_shared();
        v8::V8::initialize_platform(platform);
        v8::V8::initialize();
    });
}

pub(crate) struct V8Runtime {
    context: v8::Global<v8::Context>,
    window: Rc<RefCell<WindowCapture>>,
    network_tasks: Rc<RefCell<NetworkTasks>>,
    pub(super) registry: Rc<NodeRegistry>,
    document: NodePtr,
    // Must be declared last so every `v8::Global` inside `context`, `window`,
    // and `registry` drops while the isolate is alive and entered, before
    // `OwnedIsolate::drop` exits and disposes V8.
    isolate: v8::OwnedIsolate,
    /// Has no handles, and goes after the isolate, which may post tasks until
    /// it is disposed.
    inbox: inbox::Registered,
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

impl V8Runtime {
    #[allow(dead_code)]
    pub(crate) fn new(document: NodePtr) -> Self {
        Self::with_render_document(document, None)
    }

    pub(crate) fn with_render_document(
        document: NodePtr,
        render_document: Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>,
    ) -> Self {
        Self::with_capabilities(
            document,
            render_document,
            crate::identity::Capabilities::all(),
        )
    }

    pub(crate) fn with_capabilities(
        document: NodePtr,
        render_document: Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>,
        capabilities: crate::identity::Capabilities,
    ) -> Self {
        Self::with_profile(
            document,
            render_document,
            capabilities,
            crate::fetch::profile::ProfileContext::shared_default(),
        )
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

    /// Lets other threads stop what runs here.
    pub(super) fn isolate_handle(&self) -> v8::IsolateHandle {
        self.isolate.thread_safe_handle()
    }

    /// Toggle the native-custom-element-reactions A/B flag at runtime, updating
    /// both the native registry and the JS-visible global so the shim's
    /// suppression check stays in sync. Test-only; production reads the env var
    /// at construction.
    #[cfg(test)]
    pub(crate) fn set_native_ce_reactions(&mut self, on: bool) {
        self.registry.native_ce_reactions.set(on);
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        let val = v8::Boolean::new(scope, on);
        super::internals::set(scope, "__aurora_native_ce_reactions__", val.into());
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

    /// Evaluate a script and return its completion value as a string.
    /// Test/diagnostic helper; the `JsRuntime` trait only reports errors.
    #[cfg(test)]
    pub(crate) fn eval_to_string(&mut self, source: &str) -> Result<String, String> {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        compile_and_run(scope, source)
    }

    /// Like [`Self::eval_to_string`], with the engine's private object in
    /// scope as `__aurora`, for tests that drive engine hooks directly.
    #[cfg(test)]
    pub(crate) fn eval_with_internals(&mut self, source: &str) -> Result<String, String> {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        frames::activate_pending(scope, &self.registry);
        let source = serde_json::to_string(source).expect("a string serializes");
        let wrapped = format!("(function (__aurora) {{ return eval({source}); }})");
        let code = v8_str(scope, &wrapped);
        let function = v8::Script::compile(scope, code, None)
            .and_then(|script| script.run(scope))
            .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
            .ok_or_else(|| exception_message(scope, "compile error"))?;
        let internals = super::internals::object(scope);
        let global = scope.get_current_context().global(scope);
        match function.call(scope, global.into(), &[internals.into()]) {
            Some(value) => Ok(value.to_rust_string_lossy(scope)),
            None => Err(exception_message(scope, "uncaught exception")),
        }
    }

    #[cfg(test)]
    pub(super) fn weak_owners(
        &self,
    ) -> (
        std::rc::Weak<NodeRegistry>,
        std::rc::Weak<RefCell<WindowCapture>>,
        std::rc::Weak<RefCell<NetworkTasks>>,
    ) {
        (
            Rc::downgrade(&self.registry),
            Rc::downgrade(&self.window),
            Rc::downgrade(&self.network_tasks),
        )
    }
}

impl Drop for V8Runtime {
    fn drop(&mut self) {
        // `OwnedIsolate::drop` asserts its isolate is the thread's current one
        // and exits it. The runtime keeps its isolate un-entered at rest, so
        // enter here (unbalanced on purpose — `isolate` is the last field and
        // performs the matching exit).
        let isolate: &v8::Isolate = &self.isolate;
        unsafe { isolate.enter() };
        // A worker may have been stopped in the middle of a script.
        isolate.cancel_terminate_execution();

        // Release every context slot and V8 `Global` handle while the isolate
        // is alive and entered so `NodeRegistry`, `WindowCapture`,
        // `NetworkTasks`, and every DOM node drop cleanly with zero leaks.
        {
            v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
            let ctx = scope.get_current_context();
            let _ = ctx.remove_slot::<NodeRegistry>();
            let _ = ctx.remove_slot::<RefCell<WindowCapture>>();
            let _ = ctx.remove_slot::<RefCell<NetworkTasks>>();
        }
        self.window.borrow_mut().messages.clear();
        self.window.borrow_mut().timers.clear();
        self.window.borrow_mut().animation_frames.clear();
        self.network_tasks.borrow_mut().clear();
        self.inbox.close();
        self.registry.clear_v8_handles();
    }
}

fn ctx_registry(scope: &v8::PinScope<'_, '_>) -> Option<Rc<NodeRegistry>> {
    scope.get_current_context().get_slot::<NodeRegistry>()
}

fn ctx_registry_and_document(scope: &v8::PinScope<'_, '_>) -> Option<(Rc<NodeRegistry>, NodePtr)> {
    let registry = ctx_registry(scope)?;
    let document = registry.document.borrow().clone()?;
    Some((registry, document))
}

fn ctx_window(scope: &v8::PinScope<'_, '_>) -> Option<Rc<RefCell<WindowCapture>>> {
    scope
        .get_current_context()
        .get_slot::<RefCell<WindowCapture>>()
}

fn ctx_network(scope: &v8::PinScope<'_, '_>) -> Option<Rc<RefCell<NetworkTasks>>> {
    scope
        .get_current_context()
        .get_slot::<RefCell<NetworkTasks>>()
}

fn v8_str<'s>(scope: &v8::PinScope<'s, '_, ()>, s: &str) -> v8::Local<'s, v8::String> {
    v8::String::new(scope, s).expect("failed to create V8 string")
}

/// Compile and run a script, returning its completion value stringified.
pub(super) fn compile_and_run(
    scope: &mut v8::PinnedRef<'_, v8::TryCatch<v8::HandleScope>>,
    source: &str,
) -> Result<String, String> {
    compile_and_run_at(scope, source, None)
}

/// Like [`compile_and_run`], with `url` as the script's resource name, so
/// stack traces, `ErrorEvent.filename` and `error.stack` name the script the
/// way browsers do. Engine-internal scripts pass `None`.
pub(super) fn compile_and_run_at(
    scope: &mut v8::PinnedRef<'_, v8::TryCatch<v8::HandleScope>>,
    source: &str,
    url: Option<&str>,
) -> Result<String, String> {
    if let Some(registry) = ctx_registry(scope) {
        frames::activate_pending(scope, &registry);
    }
    // Verbose: the window hears about an exception before this returns.
    scope.set_verbose(true);
    let result = compile_at(scope, source, url)
        .and_then(|script| script.run(scope))
        .map(|value| value.to_rust_string_lossy(scope));
    scope.set_verbose(false);
    result.ok_or_else(|| exception_message(scope, "uncaught exception"))
}

/// Compiles a script that comes from `url`; `None` with an exception pending.
pub(super) fn compile_at<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    source: &str,
    url: Option<&str>,
) -> Option<v8::Local<'s, v8::Script>> {
    let Some(code) = v8::String::new(scope, source) else {
        type_error(scope, "script source exceeds V8 string limits");
        return None;
    };
    let shared = url
        .zip(ctx_registry(scope))
        .is_some_and(|(url, registry)| script_errors::is_same_origin(&registry, url));
    let origin = url.and_then(|url| v8::String::new(scope, url)).map(|name| {
        v8::ScriptOrigin::new(
            scope,
            name.into(),
            0,
            0,
            shared,
            -1,
            None,
            false,
            false,
            false,
            None,
        )
    });
    v8::Script::compile(scope, code, origin.as_ref())
}

pub(super) fn exception_message(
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
