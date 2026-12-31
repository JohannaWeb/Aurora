//! Native `History`
//! <https://html.spec.whatwg.org/multipage/nav-history-apis.html#the-history-interface>
//! over the document's session history entries: the ones `pushState` and
//! fragment navigations add. Traversal runs as a task from `tick`, fires
//! `popstate` and `hashchange`, and restores the entry's scroll position.

mod callbacks;
mod navigation;

use crate::js_v8::receiver::{Callback, in_own_window};
use std::collections::VecDeque;
use std::rc::Rc;

use super::location::{accessor, interface_template};
use super::node_create::v8_str;
use super::registry::NodeRegistry;

pub(super) use navigation::{
    fire_at, fire_at_window, navigate_to_fragment, run_tasks, traverse_by,
};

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
        Self {
            url,
            state,
            scroll: None,
            manual_scroll_restoration: false,
        }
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

    /// Whether the tab has entries before and after the current one.
    pub(super) fn can_traverse(&self) -> (bool, bool) {
        (
            self.before + self.index > 0,
            self.index + 1 < self.entries.len() + self.after,
        )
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
    let Some(prototype) = ctor
        .get(scope, key.into())
        .and_then(|p| v8::Local::<v8::Object>::try_from(p).ok())
    else {
        return;
    };
    accessor(
        scope,
        prototype,
        "length",
        in_own_window(callbacks::length_get),
        None,
        None,
        true,
    );
    accessor(
        scope,
        prototype,
        "state",
        in_own_window(callbacks::state_get),
        None,
        None,
        true,
    );
    accessor(
        scope,
        prototype,
        "scrollRestoration",
        in_own_window(callbacks::scroll_restoration_get),
        Some(in_own_window(callbacks::scroll_restoration_set)),
        None,
        true,
    );
    prototype_method(scope, prototype, "go", 0, callbacks::go);
    prototype_method(scope, prototype, "back", 0, callbacks::back);
    prototype_method(scope, prototype, "forward", 0, callbacks::forward);
    prototype_method(scope, prototype, "pushState", 2, callbacks::push_state);
    prototype_method(
        scope,
        prototype,
        "replaceState",
        2,
        callbacks::replace_state,
    );

    let instance = template
        .instance_template(scope)
        .new_instance(scope)
        .expect("history instance");
    let _ = instance.set_prototype(scope, prototype.into());
    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicHistory {
            instance: v8::Global::new(scope, instance),
        }));
    accessor(
        scope,
        global,
        "history",
        in_own_window(callbacks::history_get),
        None,
        None,
        true,
    );
}

fn prototype_method<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    prototype: v8::Local<'s, v8::Object>,
    name: &str,
    length: i32,
    callback: impl Callback,
) {
    let function = v8::FunctionTemplate::builder_raw(in_own_window(callback))
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope)
        .get_function(scope)
        .expect("History method");
    let key = v8_str(scope, name);
    prototype.define_own_property(
        scope,
        key.into(),
        function.into(),
        v8::PropertyAttribute::NONE,
    );
}

/// The registry, after checking `this` is the `History` object.
fn this_history(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<Rc<NodeRegistry>> {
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
