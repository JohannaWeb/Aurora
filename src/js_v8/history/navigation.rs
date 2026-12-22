use crate::js_v8::dom_impl;
use crate::js_v8::location;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::runtime;

use super::{Entry, Task, save_scroll};

/// `history.go(delta)`, from script or the browser.
pub(in crate::js_v8) fn traverse_by(registry: &NodeRegistry, delta: i32) {
    if delta == 0 {
        *registry.pending_navigation.borrow_mut() = Some(location::url(registry).into());
    } else {
        registry
            .history
            .borrow_mut()
            .tasks
            .push_back(Task::Traverse(delta));
    }
}

/// Run the traversals and `hashchange` events queued before this call; ones
/// they queue run on the next.
pub(in crate::js_v8) fn run_tasks(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
) -> bool {
    let tasks: Vec<Task> = registry.history.borrow_mut().tasks.drain(..).collect();
    let ran = !tasks.is_empty();
    for task in tasks {
        match task {
            Task::Traverse(delta) => traverse(scope, registry, delta),
            Task::HashChange { old, new } => {
                fire_at_window(
                    scope,
                    "HashChangeEvent",
                    "hashchange",
                    &[("oldURL", &old), ("newURL", &new)],
                    None,
                );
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
            let reachable = if outside < 0 {
                -outside <= history.before as i64
            } else {
                outside <= history.after as i64
            };
            if reachable {
                history.pending_traversal = Some(outside as i32);
            }
            return;
        }
        target as usize
    };
    let old = location::url(registry);
    save_scroll(registry);
    let (url, serialized, scroll) = {
        let mut history = registry.history.borrow_mut();
        history.index = target;
        let entry = history.current();
        let scroll = (!entry.manual_scroll_restoration)
            .then_some(entry.scroll)
            .flatten();
        (entry.url.clone(), entry.state.clone(), scroll)
    };
    location::set_url(registry, url.clone());
    let state = match &serialized {
        Some(data) => runtime::structured_deserialize(scope, data),
        None => None,
    };
    registry.history.borrow_mut().state = state.map(|state| v8::Global::new(scope, state));
    let state = state.unwrap_or_else(|| v8::null(scope).into());
    fire_at_window(scope, "PopStateEvent", "popstate", &[], Some(state));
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
            .push_back(Task::HashChange {
                old: old.to_string(),
                new: new.to_string(),
            });
    }
}

/// <https://html.spec.whatwg.org/multipage/browsing-the-web.html#navigate-fragid>,
/// after the document's URL is known to differ only in the fragment.
pub(in crate::js_v8) fn navigate_to_fragment(
    registry: &NodeRegistry,
    target: url::Url,
    replace: bool,
) {
    let old = location::url(registry);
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
    location::set_url(registry, target.clone());
    dom_impl::scroll_to_document_fragment(registry, target.fragment().unwrap_or_default());
    queue_hash_change(registry, &old, &target);
}

/// Fire a trusted `type` event constructed by the global `interface` at the
/// window, with `strings` and `state` in its init dictionary.
pub(in crate::js_v8) fn fire_at_window(
    scope: &mut v8::PinScope<'_, '_>,
    interface: &str,
    event_type: &str,
    strings: &[(&str, &str)],
    state: Option<v8::Local<v8::Value>>,
) {
    v8::tc_scope!(let scope, scope);
    let global = scope.get_current_context().global(scope);
    let key = v8_str(scope, interface);
    let Some(ctor) = global
        .get(scope, key.into())
        .and_then(|v| v8::Local::<v8::Function>::try_from(v).ok())
    else {
        return;
    };
    let init = v8::Object::new(scope);
    for (name, value) in strings {
        let key = v8_str(scope, name);
        let value = v8_str(scope, value);
        init.set(scope, key.into(), value.into());
    }
    if let Some(state) = state {
        let key = v8_str(scope, "state");
        init.set(scope, key.into(), state);
    }
    let type_name = v8_str(scope, event_type);
    let Some(event) = ctor.new_instance(scope, &[type_name.into(), init.into()]) else {
        return;
    };
    crate::js_v8::internals::trust_event(scope, event);
    let key = v8_str(scope, "dispatchEvent");
    if let Some(dispatch) = global
        .get(scope, key.into())
        .and_then(|v| v8::Local::<v8::Function>::try_from(v).ok())
    {
        let _ = dispatch.call(scope, global.into(), &[event.into()]);
    }
    if scope.has_caught() {
        log::warn!(target: "aurora::js", "{event_type} listener threw");
    }
}
