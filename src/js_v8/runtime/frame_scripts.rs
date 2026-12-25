//! Script and readiness tasks for child documents.
use std::collections::VecDeque;
use std::rc::Rc;

use crate::blitz_document::TextLoad;
use crate::dom::NodePtr;
use crate::js_v8::{internals, script_load};
use crate::runner::scripts::{ExtractedScript, ScriptSource, extract_scripts};

use super::{NodeRegistry, frames::Frame, parser_frames};

#[derive(Default)]
pub(in crate::js_v8) struct StartupScripts {
    queue: VecDeque<ExtractedScript>,
    pending: Option<TextLoad>,
}

pub(super) fn prepare(registry: &NodeRegistry, document: &NodePtr) {
    let (regular, deferred): (Vec<_>, Vec<_>) =
        extract_scripts(document).into_iter().partition(|script| {
            if !matches!(script.source, ScriptSource::External(_)) {
                return true;
            }
            !is_deferred(&script.node)
        });
    registry.startup_scripts.borrow_mut().queue = regular.into_iter().chain(deferred).collect();
}

/// Whether the parser runs this external script after the whole document.
fn is_deferred(script: &NodePtr) -> bool {
    script.borrow().as_element().is_some_and(|el| {
        el.attributes.contains_key("defer") && !el.attributes.contains_key("async")
    })
}

struct ScriptTask {
    node: NodePtr,
    source: Result<String, String>,
    url: Option<String>,
    external: bool,
    deferred: bool,
}

fn next_startup_script(registry: &NodeRegistry) -> Option<ScriptTask> {
    let mut scripts = registry.startup_scripts.borrow_mut();
    let front = scripts.queue.front()?;
    let mut url = None;
    let mut external = false;
    let source = match &front.source {
        ScriptSource::Inline(source) => Ok(source.clone()),
        ScriptSource::External(src) => {
            external = true;
            url = registry.base_url().join(src).ok().map(String::from);
            if scripts.pending.is_none() {
                scripts.pending = registry.load_script(src);
            }
            match &scripts.pending {
                Some(request) => request.take()?,
                None => Err("Invalid frame script URL".into()),
            }
        }
    };
    scripts.pending.take();
    let node = scripts.queue.pop_front()?.node;
    Some(ScriptTask {
        deferred: external && is_deferred(&node),
        node,
        source,
        url,
        external,
    })
}

pub(super) fn run(isolate: &mut v8::OwnedIsolate, frame: &Frame) -> bool {
    let registry = &frame.registry;
    if registry.ready_state.get() == "complete" && !script_load::has_ready(registry) {
        return false;
    }
    v8::scope_with_context!(let scope, &mut *isolate, &frame.context);
    let mut progressed = false;
    while let Some(task) = next_startup_script(registry) {
        if task.deferred {
            parser_frames::finished(registry);
        } else {
            parser_frames::reached(registry, &task.node);
        }
        run_script(scope, registry, task);
        progressed = true;
    }
    if !registry.startup_scripts.borrow().queue.is_empty() {
        return progressed;
    }

    if registry.ready_state.get() == "loading" {
        parser_frames::finished(registry);
    }
    script_load::run_inline(scope, registry);
    for (node, source) in script_load::take_ready(registry) {
        let url = node
            .borrow()
            .as_element()
            .and_then(|el| el.attributes.get("src"))
            .and_then(|src| registry.base_url().join(src).ok())
            .map(String::from);
        run_script(
            scope,
            registry,
            ScriptTask {
                node,
                source,
                url,
                external: true,
                deferred: false,
            },
        );
        progressed = true;
    }

    let global = scope.get_current_context().global(scope);
    if registry.ready_state.get() == "loading" && !script_load::has_pending(registry) {
        registry.ready_state.set("interactive");
        dispatch_readiness(scope, global, "DOMContentLoaded");
        progressed = true;
    }
    if registry.ready_state.get() == "interactive"
        && !script_load::has_pending(registry)
        && !super::frames::has_pending_loads(registry)
    {
        registry.ready_state.set("complete");
        dispatch_readiness(scope, global, "load");
        progressed = true;
    }
    progressed
}

fn run_script(scope: &mut v8::PinScope<'_, '_>, registry: &Rc<NodeRegistry>, task: ScriptTask) {
    let loaded = task.source.is_ok();
    if let Ok(source) = task.source {
        let previous = registry.current_script.replace(Some(task.node.clone()));
        v8::tc_scope!(let scope, scope);
        let document_url = registry.url.borrow().to_string();
        let name = task.url.as_deref().unwrap_or(&document_url);
        if let Err(error) = super::compile_and_run_at(scope, &source, Some(name)) {
            log::warn!(target: "aurora::js", "iframe script: {error}");
        }
        registry.current_script.replace(previous);
    }
    if task.external {
        let document = registry.document.borrow().clone();
        if let Some(hook) = internals::hook(scope, "__aurora_fire_load_event__")
            && let Some(document) = document
        {
            v8::tc_scope!(let scope, scope);
            let global = scope.get_current_context().global(scope);
            let element =
                crate::js_v8::node_create::create_js_node(scope, task.node, registry, &document);
            let loaded = v8::Boolean::new(scope, loaded);
            hook.call(scope, global.into(), &[element.into(), loaded.into()]);
        }
    }
}

fn dispatch_readiness(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>, name: &str) {
    if let Some(hook) = internals::hook(scope, "__aurora_iframe_readiness__") {
        v8::tc_scope!(let scope, scope);
        let name = super::v8_str(scope, name);
        hook.call(scope, global.into(), &[name.into()]);
    }
}
