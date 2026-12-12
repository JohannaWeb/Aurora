use super::debug::log_youtube_debug_state;
use super::pump::pump_ready_work;
use crate::blitz_document::BlitzDocument;
use crate::identity::Identity;
use crate::runner::scripts::extract_scripts;
use std::cell::RefCell;
use std::env;
use std::rc::Rc;

// Scripts larger than this are skipped as a memory/time safety bound.
// V8 runs real-world bundles fine, so these budgets are sized for modern
// multi-MB sites (e.g. YouTube) rather than an interpreter-only engine.
const MAX_SCRIPT_BYTES: usize = 16 * 1024 * 1024; // 16 MB per script
const MAX_TOTAL_SCRIPT_BYTES: usize = 32 * 1024 * 1024; // 32 MB across all scripts

pub(crate) fn run_scripts(
    dom: &crate::dom::NodePtr,
    base_url: Option<&str>,
    identity: &Identity,
    render_document: Option<Rc<RefCell<BlitzDocument>>>,
) -> Option<Box<dyn crate::js_engine::JsRuntime>> {
    let scripts = extract_scripts(dom);
    if scripts.is_empty() {
        return None;
    }

    let total = scripts.len();
    log::info!("[JS] processing {} scripts", total);

    // Fetch all external scripts in parallel, preserving order for execution.
    let fetched: Vec<Option<String>> = {
        let handles: Vec<_> = scripts
            .iter()
            .map(|script| {
                let base = base_url.map(str::to_string);
                let identity = identity.clone();
                let source = script.source.clone();
                let is_url = script.is_url;
                std::thread::spawn(move || fetch_script(source, is_url, base.as_deref(), &identity))
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or(None))
            .collect()
    };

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
    let mut total_script_bytes = 0usize;
    for (script, content) in scripts.iter().zip(fetched) {
        let Some(content) = content else { continue };
        if total_script_bytes + content.len() > MAX_TOTAL_SCRIPT_BYTES {
            eprintln!(
                "JS: skipping script ({} KB, over {}KB total limit)",
                content.len() / 1024,
                MAX_TOTAL_SCRIPT_BYTES / 1024
            );
            continue;
        }
        total_script_bytes += content.len();
        runtime.set_current_script(Some(&script.node));
        if let Err(e) = runtime.execute(&content) {
            crate::logging::track_js_exception(&e);
        }
        runtime.set_current_script(None);
        pump_ready_work(runtime.as_mut(), false);
    }
    log_youtube_debug_state(runtime.as_mut(), "after-scripts");
    runtime.fire_dom_content_loaded();
    pump_ready_work(runtime.as_mut(), false);
    log_youtube_debug_state(runtime.as_mut(), "after-domcontentloaded");
    runtime.fire_load();
    pump_ready_work(runtime.as_mut(), true);
    log_youtube_debug_state(runtime.as_mut(), "after-load");
    run_env_probe_script(runtime.as_mut());
    Some(runtime)
}

/// Debug hook: execute the JS file named by `AURORA_PROBE_JS` after the boot
/// sequence settles, so page state can be inspected without recompiling.
/// Intentionally does nothing unless the env var is set.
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

    let base = base_url?;
    let full_url = match crate::fetch::resolve_relative_url(base, &source) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("Failed to resolve script URL {source}: {e}");
            return None;
        }
    };

    log::info!(target: "aurora::net", "[NET] GET {} (script)", full_url);
    let content = match crate::fetch::fetch_string(&full_url, identity) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Failed to fetch script {full_url}: {e}");
            return None;
        }
    };

    if content.len() > MAX_SCRIPT_BYTES {
        eprintln!(
            "JS: skipping {} ({} KB, over {}KB limit)",
            full_url,
            content.len() / 1024,
            MAX_SCRIPT_BYTES / 1024
        );
        return None;
    }

    Some(content)
}
