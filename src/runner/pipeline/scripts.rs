use super::debug::log_youtube_debug_state;
use super::pump::{BootPump, drain_ready_work, pump_ready_work};
use super::script_fetch::{self, MAX_SCRIPT_BYTES, ScriptBudget};
use crate::blitz_document::{BlitzDocument, TextLoad};
use crate::identity::Identity;
use crate::runner::scripts::{ExtractedScript, ScriptSource, ScriptTiming, extract_scripts};
use std::cell::RefCell;
use std::env;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// A script whose turn has come.
struct PageScript {
    node: crate::dom::NodePtr,
    source: PageSource,
}

enum PageSource {
    Inline(String),
    /// Runs once it is there, and all that follow wait for it.
    External(TextLoad),
    /// May run from now on, whenever it arrives.
    Async(TextLoad),
}

/// Runs the document's scripts, up to its `load` event. A document without any
/// has a runtime too, as clicks, keys and frames come to life in there.
///
/// Each script runs as soon as it has arrived and those before it are done.
/// `async` ones run whenever they arrive after that; with [`BootPump::Drain`] the event
/// loop runs those that take longer than everything else, and then fires
/// `load`.
pub(crate) fn run_scripts(
    dom: &crate::dom::NodePtr,
    base_url: Option<&str>,
    identity: &Identity,
    render_document: Option<Rc<RefCell<BlitzDocument>>>,
    boot: BootPump,
) -> Box<dyn crate::js_engine::JsRuntime> {
    let scripts = extract_scripts(dom);
    log::info!("[JS] processing {} scripts", scripts.len());
    let scripts = start_loading(scripts, base_url, identity);

    let mut runtime: Box<dyn crate::js_engine::JsRuntime> = crate::js_engine::create_runtime(
        crate::js_engine::EngineKind::from_env(),
        dom,
        render_document,
        identity.capabilities.clone(),
    )
    .expect("V8 backend is required for JavaScript execution");
    if let Some(url) = base_url {
        runtime.set_document_url(url);
    }

    for PageScript { node, source } in scripts {
        let content = match source {
            PageSource::Inline(text) => text,
            PageSource::External(load) => match wait_for(&load, runtime.as_mut()) {
                Some(text) => text,
                None => continue,
            },
            PageSource::Async(load) => {
                runtime.run_async_script(&node, load);
                continue;
            }
        };
        runtime.set_current_script(Some(&node));
        let result = match script_url(&node, base_url) {
            Some(url) => runtime.execute_script_at(&content, &url),
            None => runtime.execute(&content),
        };
        if let Err(e) = result {
            crate::logging::track_js_exception(&e);
        }
        runtime.set_current_script(None);
        pump_ready_work(runtime.as_mut(), false, boot);
    }
    log_youtube_debug_state(runtime.as_mut(), "after-scripts");
    runtime.fire_dom_content_loaded();
    pump_ready_work(runtime.as_mut(), false, boot);
    log_youtube_debug_state(runtime.as_mut(), "after-domcontentloaded");
    runtime.fire_load_after_scripts();
    while boot == BootPump::Settle && runtime.awaits_load() {
        pump_ready_work(runtime.as_mut(), false, boot);
    }
    pump_ready_work(runtime.as_mut(), true, boot);
    log_youtube_debug_state(runtime.as_mut(), "after-load");
    run_env_probe_script(runtime.as_mut());
    runtime
}

/// Starts to download the external scripts. Returns all scripts in the order
/// of their turns.
fn start_loading(
    mut scripts: Vec<ExtractedScript>,
    base_url: Option<&str>,
    identity: &Identity,
) -> Vec<PageScript> {
    // On a standing clock nothing may depend on what arrives first. All
    // scripts run in document order there.
    let in_order = crate::clock::is_standing();
    if !in_order {
        // An `async` script stays behind the blocking ones above it: a parser
        // only gets to it when those are done.
        scripts.sort_by_key(|script| script.timing == ScriptTiming::Deferred);
    }
    let budget = Arc::new(ScriptBudget::default());
    let mut external = Vec::new();
    // Inline scripts count first, as they are here already.
    let scripts: Vec<_> = scripts
        .into_iter()
        .filter_map(|script| {
            let text = match script.source {
                ScriptSource::Inline(text) => Some(budget.inline(text)?),
                ScriptSource::External(source) => {
                    external.push(source);
                    None
                }
            };
            Some((script.node, script.timing, text))
        })
        .collect();
    let mut loads = script_fetch::start(external, base_url, identity, &budget).into_iter();
    let mut load = || loads.next().expect("one load for each source");
    scripts
        .into_iter()
        .map(|(node, timing, text)| {
            let source = match text {
                Some(text) => PageSource::Inline(text),
                None if timing == ScriptTiming::Async && !in_order => PageSource::Async(load()),
                None => PageSource::External(load()),
            };
            PageScript { node, source }
        })
        .collect()
}

/// Waits for a script while the page goes on. `None` if it could not be
/// loaded.
fn wait_for(load: &TextLoad, runtime: &mut dyn crate::js_engine::JsRuntime) -> Option<String> {
    while !load.is_finished() {
        if !crate::clock::is_standing() {
            drain_ready_work(runtime);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    load.take()?.ok()
}

/// The URL a script runs as: its `src` resolved against the document if it
/// has one, otherwise (inline) the document's own URL.
fn script_url(node: &crate::dom::NodePtr, base_url: Option<&str>) -> Option<String> {
    let base = base_url?;
    let src = node.attribute("src");
    match src {
        Some(src) => crate::fetch::resolve_relative_url(base, &src).ok(),
        None => Some(base.to_string()),
    }
}

/// Debug hook: execute the JS file named by `AURORA_PROBE_JS` after the boot
/// sequence settles, so page state can be inspected without recompiling.
fn run_env_probe_script(runtime: &mut dyn crate::js_engine::JsRuntime) {
    let Ok(path) = env::var("AURORA_PROBE_JS") else {
        return;
    };
    match std::fs::read_to_string(&path) {
        Ok(source) => {
            if let Err(e) = runtime.execute(&source) {
                eprintln!("[probe] {path} threw: {e}");
            }
        }
        Err(e) => eprintln!("[probe] failed to read {path}: {e}"),
    }
}

#[allow(dead_code)]
pub fn fetch_script(
    source: String,
    is_url: bool,
    base_url: Option<&str>,
    identity: &Identity,
) -> Option<String> {
    if !is_url {
        return if source.len() <= MAX_SCRIPT_BYTES {
            Some(source)
        } else {
            eprintln!(
                "JS: skipping inline script ({} KB, over limit)",
                source.len() / 1024
            );
            None
        };
    }
    script_fetch::fetch_capped(&source, base_url, identity, MAX_SCRIPT_BYTES).ok()
}
