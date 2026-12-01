//! Native `History`
//! <https://html.spec.whatwg.org/multipage/nav-history-apis.html#the-history-interface>
//! over the document's session history entries: the ones `pushState` and
//! fragment navigations add. Traversal runs as a task from `tick`, fires
//! `popstate` and `hashchange`, and restores the entry's scroll position.

use std::collections::VecDeque;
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

/// The document's session history.
pub(super) struct HistoryState {
    entries: Vec<Entry>,
    index: usize,
    /// The current entry's state, deserialized once.
    state: Option<v8::Global<v8::Value>>,
    tasks: VecDeque<Task>,
    /// The tab's entries for other documents, before and after this one's.
    before: usize,
    after: usize,
    /// A traversal past this document's entries, by that many documents, for
    /// the window to perform.
    pending_traversal: Option<i32>,
}

/// <https://html.spec.whatwg.org/multipage/browsing-the-web.html#session-history-entry>
struct Entry {
    url: url::Url,
    /// Serialized classic history API state; `None` is null.
    state: Option<Vec<u8>>,
    /// The scroll position when the document last left this entry.
    scroll: Option<(f64, f64)>,
    manual_scroll_restoration: bool,
}

impl Entry {
    fn new(url: url::Url, state: Option<Vec<u8>>) -> Self {
        Self { url, state, scroll: None, manual_scroll_restoration: false }
    }
}

enum Task {
    Traverse(i32),
    HashChange { old: String, new: String },
}

impl Default for HistoryState {
    fn default() -> Self {
        let blank = url::Url::parse("about:blank").expect("about:blank parses");
        Self {
            entries: vec![Entry::new(blank, None)],
            index: 0,
            state: None,
            tasks: VecDeque::new(),
            before: 0,
            after: 0,
            pending_traversal: None,
        }
    }
}

impl HistoryState {
    fn current(&mut self) -> &mut Entry {
        &mut self.entries[self.index]
    }

    /// Drop the entries after the current one, the tab's too, and add
    /// `entry` after it.
    fn push(&mut self, entry: Entry) {
        self.entries.truncate(self.index + 1);
        self.after = 0;
        self.entries.push(entry);
        self.index += 1;
    }

    pub(super) fn has_tasks(&self) -> bool {
        !self.tasks.is_empty()
    }

    /// How many of the tab's entries are before and after this document's.
    pub(super) fn set_around(&mut self, before: usize, after: usize) {
        self.before = before;
        self.after = after;
    }

    /// The tab's entries after this document's it still has.
    pub(super) fn after(&self) -> usize {
        self.after
    }

    pub(super) fn take_pending_traversal(&mut self) -> Option<i32> {
        self.pending_traversal.take()
    }
}

/// The document's URL changed through a load: it is the current entry's.
pub(super) fn set_current_url(registry: &NodeRegistry, url: url::Url) {
    registry.history.borrow_mut().current().url = url.clone();
    super::location::set_url(registry, url);
}

/// Remember the viewport's scroll position on the entry the document leaves.
fn save_scroll(registry: &NodeRegistry) {
    let scroll = registry.scroll.get();
    registry.history.borrow_mut().current().scroll = Some(scroll);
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
    let length = {
        let history = registry.history.borrow();
        history.before + history.entries.len() + history.after
    };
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
    let mode = if registry.history.borrow_mut().current().manual_scroll_restoration { "manual" } else { "auto" };
    rv.set(v8_str(scope, mode).into());
}

/// Values outside the `ScrollRestoration` enum are ignored, as WebIDL does
/// for enum attributes.
fn scroll_restoration_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(registry) = this_history(scope, &args) else { return };
    let Some(value) = args.get(0).to_string(scope) else { return };
    match value.to_rust_string_lossy(scope).as_str() {
        "auto" => registry.history.borrow_mut().current().manual_scroll_restoration = false,
        "manual" => registry.history.borrow_mut().current().manual_scroll_restoration = true,
        _ => {}
    }
}

/// <https://html.spec.whatwg.org/multipage/nav-history-apis.html#dom-history-go>:
/// `go(0)` reloads; other deltas queue a traversal.
fn go(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(registry) = this_history(scope, &args) else { return };
    let delta = args.get(0).int32_value(scope).unwrap_or(0);
    traverse_by(&registry, delta);
}

fn back(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(registry) = this_history(scope, &args) else { return };
    traverse_by(&registry, -1);
}

fn forward(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(registry) = this_history(scope, &args) else { return };
    traverse_by(&registry, 1);
}

/// `history.go(delta)`, from script or the browser.
pub(super) fn traverse_by(registry: &NodeRegistry, delta: i32) {
    if delta == 0 {
        *registry.pending_navigation.borrow_mut() = Some(super::location::url(registry).into());
    } else {
        registry.history.borrow_mut().tasks.push_back(Task::Traverse(delta));
    }
}

/// Run the traversals and `hashchange` events queued before this call; ones
/// they queue run on the next.
pub(super) fn run_tasks(scope: &mut v8::PinScope<'_, '_>, registry: &NodeRegistry) -> bool {
    let tasks: Vec<Task> = registry.history.borrow_mut().tasks.drain(..).collect();
    let ran = !tasks.is_empty();
    for task in tasks {
        match task {
            Task::Traverse(delta) => traverse(scope, registry, delta),
            Task::HashChange { old, new } => {
                fire(scope, "HashChangeEvent", "hashchange", &[("oldURL", &old), ("newURL", &new)], None);
            }
        }
    }
    ran
}

/// <https://html.spec.whatwg.org/multipage/browsing-the-web.html#apply-the-history-step>
/// for a traversal within the document.
fn traverse(scope: &mut v8::PinScope<'_, '_>, registry: &NodeRegistry, delta: i32) {
    let target = {
        let mut history = registry.history.borrow_mut();
        let target = history.index as i64 + i64::from(delta);
        let last = history.entries.len() as i64 - 1;
        if !(0..=last).contains(&target) {
            // Past this document's entries: the window traverses by
            // documents, each of which has one entry here.
            let outside = if target < 0 { target } else { target - last };
            let reachable = if outside < 0 { -outside <= history.before as i64 } else { outside <= history.after as i64 };
            if reachable {
                history.pending_traversal = Some(outside as i32);
            }
            return;
        }
        target as usize
    };
    let old = super::location::url(registry);
    save_scroll(registry);
    let (url, serialized, scroll) = {
        let mut history = registry.history.borrow_mut();
        history.index = target;
        let entry = history.current();
        let scroll = (!entry.manual_scroll_restoration).then_some(entry.scroll).flatten();
        (entry.url.clone(), entry.state.clone(), scroll)
    };
    super::location::set_url(registry, url.clone());
    let state = match &serialized {
        Some(data) => super::runtime::structured_deserialize(scope, data),
        None => None,
    };
    registry.history.borrow_mut().state = state.map(|state| v8::Global::new(scope, state));
    let state = state.unwrap_or_else(|| v8::null(scope).into());
    fire(scope, "PopStateEvent", "popstate", &[], Some(state));
    if let Some((x, y)) = scroll {
        registry.scroll_viewport_to(x, y);
    }
    queue_hash_change(registry, &old, &url);
}

fn queue_hash_change(registry: &NodeRegistry, old: &url::Url, new: &url::Url) {
    if old.fragment() != new.fragment() {
        registry
            .history
            .borrow_mut()
            .tasks
            .push_back(Task::HashChange { old: old.to_string(), new: new.to_string() });
    }
}

/// <https://html.spec.whatwg.org/multipage/browsing-the-web.html#navigate-fragid>,
/// after the document's URL is known to differ only in the fragment.
pub(super) fn navigate_to_fragment(registry: &NodeRegistry, target: url::Url, replace: bool) {
    let old = super::location::url(registry);
    save_scroll(registry);
    {
        let mut history = registry.history.borrow_mut();
        if replace || target == old {
            history.current().url = target.clone();
        } else {
            let state = history.current().state.clone();
            history.push(Entry::new(target.clone(), state));
        }
    }
    super::location::set_url(registry, target.clone());
    super::dom_impl::scroll_to_document_fragment(registry, target.fragment().unwrap_or_default());
    queue_hash_change(registry, &old, &target);
}

/// Fire a trusted `type` event constructed by the global `interface` at the
/// window, with `strings` and `state` set on it.
fn fire(
    scope: &mut v8::PinScope<'_, '_>,
    interface: &str,
    event_type: &str,
    strings: &[(&str, &str)],
    state: Option<v8::Local<v8::Value>>,
) {
    v8::tc_scope!(let scope, scope);
    let global = scope.get_current_context().global(scope);
    let key = v8_str(scope, interface);
    let Some(ctor) = global.get(scope, key.into()).and_then(|v| v8::Local::<v8::Function>::try_from(v).ok()) else {
        return;
    };
    let type_name = v8_str(scope, event_type);
    let Some(event) = ctor.new_instance(scope, &[type_name.into()]) else { return };
    for (name, value) in strings {
        let key = v8_str(scope, name);
        let value = v8_str(scope, value);
        event.set(scope, key.into(), value.into());
    }
    if let Some(state) = state {
        let key = v8_str(scope, "state");
        event.set(scope, key.into(), state);
    }
    let key = v8_str(scope, "isTrusted");
    let trusted = v8::Boolean::new(scope, true);
    event.set(scope, key.into(), trusted.into());
    let key = v8_str(scope, "dispatchEvent");
    if let Some(dispatch) = global.get(scope, key.into()).and_then(|v| v8::Local::<v8::Function>::try_from(v).ok()) {
        let _ = dispatch.call(scope, global.into(), &[event.into()]);
    }
    if scope.has_caught() {
        log::warn!(target: "aurora::js", "{event_type} listener threw");
    }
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
    if push {
        save_scroll(&registry);
    }
    {
        let mut history = registry.history.borrow_mut();
        if push {
            let manual = history.current().manual_scroll_restoration;
            history.push(Entry { manual_scroll_restoration: manual, ..Entry::new(new_url.clone(), Some(serialized)) });
        } else {
            let entry = history.current();
            entry.url = new_url.clone();
            entry.state = Some(serialized);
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
