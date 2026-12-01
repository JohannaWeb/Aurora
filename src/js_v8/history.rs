//! Native `History`
//! <https://html.spec.whatwg.org/multipage/nav-history-apis.html#the-history-interface>.

use std::rc::Rc;

use v8::MapFnTo;

use super::dom_exception::throw_dom_exception;
use super::location::{accessor, interface_template};
use super::node_create::v8_str;
use super::registry::NodeRegistry;

/// The `History` object, for brand checks.
struct IntrinsicHistory {
    instance: v8::Global<v8::Object>,
}

/// What `History` reflects of the document's session history.
pub(super) struct HistoryState {
    length: usize,
    /// The current entry's state, deserialized once.
    state: Option<v8::Global<v8::Value>>,
    manual_scroll_restoration: bool,
}

impl Default for HistoryState {
    fn default() -> Self {
        Self { length: 1, state: None, manual_scroll_restoration: false }
    }
}

pub(super) fn install<'s>(scope: &mut v8::PinScope<'s, '_>, global: v8::Local<'s, v8::Object>) {
    let template = interface_template(scope, "History");
    let ctor = template.get_function(scope).expect("History constructor");
    global.set(scope, v8_str(scope, "History").into(), ctor.into());
    let key = v8_str(scope, "prototype");
    let Some(prototype) = ctor.get(scope, key.into()).and_then(|p| v8::Local::<v8::Object>::try_from(p).ok()) else {
        return;
    };
    accessor(scope, prototype, "length", length_get.map_fn_to(), None, None, true);
    accessor(scope, prototype, "state", state_get.map_fn_to(), None, None, true);
    accessor(
        scope,
        prototype,
        "scrollRestoration",
        scroll_restoration_get.map_fn_to(),
        Some(scroll_restoration_set.map_fn_to()),
        None,
        true,
    );
    prototype_method(scope, prototype, "go", 0, go);
    prototype_method(scope, prototype, "back", 0, back);
    prototype_method(scope, prototype, "forward", 0, forward);
    prototype_method(scope, prototype, "pushState", 2, push_state);
    prototype_method(scope, prototype, "replaceState", 2, replace_state);

    let instance = template.instance_template(scope).new_instance(scope).expect("history instance");
    let _ = instance.set_prototype(scope, prototype.into());
    scope.get_current_context().set_slot(Rc::new(IntrinsicHistory {
        instance: v8::Global::new(scope, instance),
    }));
    accessor(scope, global, "history", history_get.map_fn_to(), None, None, true);
}

fn prototype_method<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    prototype: v8::Local<'s, v8::Object>,
    name: &str,
    length: i32,
    callback: impl v8::MapFnTo<v8::FunctionCallback>,
) {
    let function = v8::FunctionTemplate::builder(callback)
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .get_function(scope)
        .expect("History method");
    let key = v8_str(scope, name);
    prototype.define_own_property(scope, key.into(), function.into(), v8::PropertyAttribute::NONE);
}

/// The registry, after checking `this` is the `History` object.
fn this_history(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments) -> Option<Rc<NodeRegistry>> {
    let context = scope.get_current_context();
    let is_history = context
        .get_slot::<IntrinsicHistory>()
        .is_some_and(|slot| v8::Local::new(scope, &slot.instance) == args.this());
    if !is_history {
        let message = v8_str(scope, "Illegal invocation");
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return None;
    }
    context.get_slot::<NodeRegistry>()
}

fn history_get(scope: &mut v8::PinScope<'_, '_>, _: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    if let Some(slot) = scope.get_current_context().get_slot::<IntrinsicHistory>() {
        rv.set(v8::Local::new(scope, &slot.instance).into());
    }
}

fn length_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    let Some(registry) = this_history(scope, &args) else { return };
    let length = registry.history.borrow().length;
    rv.set(v8::Number::new(scope, length as f64).into());
}

fn state_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    let Some(registry) = this_history(scope, &args) else { return };
    let state = registry.history.borrow().state.clone();
    match state {
        Some(state) => rv.set(v8::Local::new(scope, state)),
        None => rv.set_null(),
    }
}

fn scroll_restoration_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    let Some(registry) = this_history(scope, &args) else { return };
    let mode = if registry.history.borrow().manual_scroll_restoration { "manual" } else { "auto" };
    rv.set(v8_str(scope, mode).into());
}

/// Values outside the `ScrollRestoration` enum are ignored, as WebIDL does
/// for enum attributes.
fn scroll_restoration_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(registry) = this_history(scope, &args) else { return };
    let Some(value) = args.get(0).to_string(scope) else { return };
    match value.to_rust_string_lossy(scope).as_str() {
        "auto" => registry.history.borrow_mut().manual_scroll_restoration = false,
        "manual" => registry.history.borrow_mut().manual_scroll_restoration = true,
        _ => {}
    }
}

/// `go(0)` reloads. Traversal is not supported yet.
fn go(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(registry) = this_history(scope, &args) else { return };
    let delta = args.get(0).int32_value(scope).unwrap_or(0);
    if delta == 0 {
        *registry.pending_navigation.borrow_mut() = Some(super::location::url(&registry).into());
    }
}

fn back(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let _ = this_history(scope, &args);
}

fn forward(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let _ = this_history(scope, &args);
}

fn push_state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    shared_history_push_replace_state(scope, args, true);
}

fn replace_state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    shared_history_push_replace_state(scope, args, false);
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#shared-history-push/replace-state-steps>
fn shared_history_push_replace_state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, push: bool) {
    let Some(registry) = this_history(scope, &args) else { return };
    if args.length() < 2 {
        let message = v8_str(scope, "2 arguments required, but only fewer present.");
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return;
    }
    let Some(serialized) = super::runtime::structured_serialize(scope, args.get(0)) else { return };
    let current = super::location::url(&registry);
    let url_arg = args.get(2);
    let new_url = if url_arg.is_null_or_undefined() {
        current.clone()
    } else {
        let Some(value) = url_arg.to_string(scope) else { return };
        let value = value.to_rust_string_lossy(scope);
        let Ok(new_url) = current.join(&value) else {
            throw_dom_exception(scope, "SecurityError", &format!("'{value}' is not a valid URL."));
            return;
        };
        if !can_have_url_rewritten(&current, &new_url) {
            throw_dom_exception(scope, "SecurityError", &format!("A history state with URL '{new_url}' cannot be created in a document with URL '{current}'."));
            return;
        }
        new_url
    };
    let Some(state) = super::runtime::structured_deserialize(scope, &serialized) else { return };
    let state = v8::Global::new(scope, state);
    {
        let mut history = registry.history.borrow_mut();
        if push {
            history.length += 1;
        }
        history.state = Some(state);
    }
    super::location::set_url(&registry, new_url);
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#can-have-its-url-rewritten>
fn can_have_url_rewritten(document_url: &url::Url, target: &url::Url) -> bool {
    if document_url[..url::Position::BeforePath] != target[..url::Position::BeforePath] {
        return false;
    }
    if matches!(target.scheme(), "http" | "https") {
        return true;
    }
    if target.scheme() == "file" {
        return document_url.path() == target.path();
    }
    document_url[..url::Position::AfterQuery] == target[..url::Position::AfterQuery]
}
