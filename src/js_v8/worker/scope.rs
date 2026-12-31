//! A worker's global object.
//! <https://html.spec.whatwg.org/multipage/workers.html#the-workerglobalscope-common-interface>

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use super::{pack, script, with_object};
use crate::fetch::{FetchDestination, Initiator};
use crate::js_v8::capture::WindowCapture;
use crate::js_v8::dom_exception::throw_dom_exception;
use crate::js_v8::location::interface_template;
use crate::js_v8::navigator::interface::{expose, inherit_event_target, operation};
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::runtime::compile_at;
use crate::js_v8::runtime::inbox::Inbox;
use crate::js_v8::window_members;

/// What a worker's global object keeps of what the engine sets up, besides the
/// language itself. The rest is for windows.
const EXPOSED: &[&str] = &[
    "AbortController",
    "AbortSignal",
    "Blob",
    "Crypto",
    "CryptoKey",
    "CustomEvent",
    "DOMException",
    "ErrorEvent",
    "Event",
    "EventTarget",
    "File",
    "FormData",
    "Headers",
    "MediaCapabilities",
    "MessageChannel",
    "MessageEvent",
    "MessagePort",
    "NetworkInformation",
    "Performance",
    "PerformanceEntry",
    "PerformanceMark",
    "PerformanceMeasure",
    "PerformanceObserver",
    "PermissionStatus",
    "Permissions",
    "ProgressEvent",
    "PromiseRejectionEvent",
    "ReadableStream",
    "ReadableStreamDefaultController",
    "ReadableStreamDefaultReader",
    "Request",
    "Response",
    "SubtleCrypto",
    "TextDecoder",
    "TextEncoder",
    "URL",
    "URLSearchParams",
    "WebSocket",
    "Worker",
    "WorkerLocation",
    "WorkerNavigator",
    "XMLHttpRequest",
    "atob",
    "btoa",
    "clearInterval",
    "clearTimeout",
    "console",
    "crossOriginIsolated",
    "crypto",
    "fetch",
    "isSecureContext",
    "location",
    "name",
    "navigator",
    "onerror",
    "onlanguagechange",
    "onmessage",
    "onmessageerror",
    "onoffline",
    "ononline",
    "onrejectionhandled",
    "onunhandledrejection",
    "origin",
    "performance",
    "queueMicrotask",
    "reportError",
    "self",
    "setInterval",
    "setTimeout",
    "structuredClone",
    "trustedTypes",
];

/// What `WorkerNavigator.prototype` keeps of `Navigator`'s.
const NAVIGATOR: &[&str] = &[
    "appCodeName",
    "appName",
    "appVersion",
    "connection",
    "constructor",
    "deviceMemory",
    "hardwareConcurrency",
    "language",
    "languages",
    "mediaCapabilities",
    "onLine",
    "permissions",
    "platform",
    "product",
    "userAgent",
];

/// The window that made the worker, or the worker that did.
#[derive(Clone)]
pub(in crate::js_v8) struct Parent {
    inbox: Arc<Inbox>,
    id: u32,
}

impl Parent {
    pub(super) fn new(inbox: Arc<Inbox>, id: u32) -> Self {
        Self { inbox, id }
    }

    /// Has the parent do something with its `Worker`, in a task of its own.
    pub(in crate::js_v8) fn post(
        &self,
        act: impl for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i>, v8::Local<'s, v8::Object>)
        + Send
        + 'static,
    ) {
        let id = self.id;
        self.inbox.post(move |scope| with_object(scope, id, act));
    }

    pub(super) fn forget(&self) {
        let id = self.id;
        self.inbox.post(move |scope| super::forget(scope, id));
    }
}

/// Who made the worker that runs here; `None` in a window.
pub(in crate::js_v8) fn parent(scope: &v8::PinScope<'_, '_>) -> Option<Rc<Parent>> {
    scope.get_current_context().get_slot::<Parent>()
}

pub(in crate::js_v8) fn is_worker(scope: &v8::PinScope<'_, '_>) -> bool {
    parent(scope).is_some()
}

/// Makes the current context a worker's. `install` sets up what windows have.
pub(in crate::js_v8) fn initialize(
    scope: &mut v8::PinScope<'_, '_>,
    parent: Parent,
    install: impl FnOnce(&mut v8::PinScope<'_, '_>),
) {
    let context = scope.get_current_context();
    let global = context.global(scope);
    let language = names(scope, global);
    context.set_slot(Rc::new(parent));
    install(scope);
    remove(scope, global, |name| {
        !language.contains(name) && !EXPOSED.contains(&name)
    });
    remove_from_navigator(scope, global);

    window_members::finish_values(scope, global, &["crypto", "trustedTypes"]);
    window_members::finish_replaceable(scope, global, &["performance"]);
    let base = interface_template(scope, "WorkerGlobalScope");
    let dedicated = interface_template(scope, "DedicatedWorkerGlobalScope");
    dedicated.inherit(base);
    if let Some(prototype) = expose(scope, global, base, "WorkerGlobalScope") {
        inherit_event_target(scope, global, prototype, "WorkerGlobalScope");
    }
    if let Some(prototype) = expose(scope, global, dedicated, "DedicatedWorkerGlobalScope") {
        global.set_prototype(scope, prototype.into());
    }
    operation(scope, global, "importScripts", 0, import_scripts, None);
    operation(scope, global, "postMessage", 1, post_message, None);
    operation(scope, global, "close", 0, close, None);
}

/// The names of what `object` has itself.
fn names(scope: &mut v8::PinScope<'_, '_>, object: v8::Local<v8::Object>) -> HashSet<String> {
    let all = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::SKIP_SYMBOLS,
        index_filter: v8::IndexFilter::SkipIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, all) else {
        return HashSet::new();
    };
    (0..names.length())
        .filter_map(|index| names.get_index(scope, index))
        .map(|name| name.to_rust_string_lossy(scope))
        .collect()
}

fn remove(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
    is_unwanted: impl Fn(&str) -> bool,
) {
    for name in names(scope, object) {
        if is_unwanted(&name) {
            let key = v8_str(scope, &name);
            object.delete(scope, key.into());
        }
    }
}

fn remove_from_navigator(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>) {
    let navigator = global.get(scope, v8_str(scope, "navigator").into());
    let Some(Ok(navigator)) = navigator.map(v8::Local::<v8::Object>::try_from) else {
        return;
    };
    remove(scope, navigator, |_| true);
    let prototype = navigator.get_prototype(scope);
    if let Some(Ok(prototype)) = prototype.map(v8::Local::<v8::Object>::try_from) {
        remove(scope, prototype, |name| !NAVIGATOR.contains(&name));
    }
}

fn post_message<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: v8::FunctionCallbackArguments<'s>,
    _: v8::ReturnValue,
) {
    if let Some(parcel) = pack(scope, &args, "DedicatedWorkerGlobalScope")
        && let Some(parent) = parent(scope)
    {
        parent.post(move |scope, worker| parcel.deliver(scope, worker.into()));
    }
}

/// The script that runs goes on, but nothing comes after it.
fn close(scope: &mut v8::PinScope<'_, '_>, _: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    Inbox::current(scope).close();
    let own = scope.get_current_context();
    if let Some(own) = own.get_slot::<std::cell::RefCell<WindowCapture>>() {
        let timers = std::mem::take(&mut own.borrow_mut().timers);
        drop(timers);
    }
}

/// <https://html.spec.whatwg.org/multipage/workers.html#import-scripts-into-worker-global-scope>
fn import_scripts(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    const FAILED: &str = "Failed to execute 'importScripts' on 'WorkerGlobalScope'";
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let mut urls = Vec::new();
    for index in 0..args.length() {
        let Some(text) = args.get(index).to_string(scope) else {
            return;
        };
        let text = text.to_rust_string_lossy(scope);
        let Ok(url) = registry.base_url().join(&text) else {
            let message = format!("{FAILED}: The URL '{text}' is invalid.");
            return throw_dom_exception(scope, "SyntaxError", &message);
        };
        urls.push(url);
    }
    let origin = registry.origin_url();
    let initiator = Initiator::resource(Some(origin.as_str()), FetchDestination::Script);
    let capabilities = registry.capabilities.borrow().clone();
    for url in urls {
        let source = script::object_url(scope, url.as_str())
            .map_or_else(|| script::fetch(&url, &initiator, &capabilities), Ok);
        let source = match source {
            Ok(source) => source,
            Err(error) => {
                log::warn!(target: "aurora::js", "importScripts {url}: {error}");
                let message = format!("{FAILED}: The script at '{url}' failed to load.");
                return throw_dom_exception(scope, "NetworkError", &message);
            }
        };
        // What it throws goes on to the caller.
        let script = compile_at(scope, &source, Some(url.as_str()));
        if script.and_then(|script| script.run(scope)).is_none() {
            return;
        }
    }
}
