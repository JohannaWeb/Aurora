use super::debug::log_youtube_debug_state;
use super::pump::{BootPump, pump_ready_work};
use crate::blitz_document::BlitzDocument;
use crate::identity::Identity;
use crate::runner::scripts::{ExtractedScript, ScriptSource, extract_scripts, has_active_content};
use std::cell::RefCell;
use std::env;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

// Scripts larger than this are skipped as a memory/time safety bound.
// V8 runs real-world bundles fine, so these budgets are sized for modern
// multi-MB sites (e.g. YouTube) rather than an interpreter-only engine.
const MAX_SCRIPT_BYTES: usize = 16 * 1024 * 1024; // 16 MB per script
const MAX_TOTAL_SCRIPT_BYTES: usize = 32 * 1024 * 1024; // 32 MB across all scripts
const MAX_CONCURRENT_SCRIPT_FETCHES: usize = 6;

pub(crate) fn run_scripts(
    dom: &crate::dom::NodePtr,
    base_url: Option<&str>,
    identity: &Identity,
    render_document: Option<Rc<RefCell<BlitzDocument>>>,
    boot: BootPump,
) -> Option<Box<dyn crate::js_engine::JsRuntime>> {
    let scripts = extract_scripts(dom);
    if scripts.is_empty() && !has_active_content(dom) {
        return None;
    }

    let total = scripts.len();
    log::info!("[JS] processing {} scripts", total);

    let (nodes, contents) = load_scripts_bounded(scripts, base_url, identity);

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

    for (node, content) in nodes.into_iter().zip(contents) {
        let Some(content) = content else { continue };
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
    runtime.fire_load();
    pump_ready_work(runtime.as_mut(), true, boot);
    log_youtube_debug_state(runtime.as_mut(), "after-load");
    run_env_probe_script(runtime.as_mut());
    Some(runtime)
}

/// Load inline and external scripts in source order while enforcing
/// `MAX_CONCURRENT_SCRIPT_FETCHES`, `MAX_SCRIPT_BYTES`, and
/// `MAX_TOTAL_SCRIPT_BYTES` **before/while** reading external payloads.
/// Inline scripts move directly without spawning OS threads or cloning.
fn load_scripts_bounded(
    scripts: Vec<ExtractedScript>,
    base_url: Option<&str>,
    identity: &Identity,
) -> (Vec<crate::dom::NodePtr>, Vec<Option<String>>) {
    let count = scripts.len();
    let mut nodes = Vec::with_capacity(count);
    let mut resolved: Vec<Option<String>> = vec![None; count];
    let mut external_jobs: Vec<(usize, String)> = Vec::new();
    let used_bytes = AtomicUsize::new(0);

    for (idx, script) in scripts.into_iter().enumerate() {
        nodes.push(script.node);
        match script.source {
            ScriptSource::Inline(text) => {
                if text.len() > MAX_SCRIPT_BYTES {
                    eprintln!(
                        "JS: skipping inline script ({} KB, over limit)",
                        text.len() / 1024
                    );
                    continue;
                }
                if reserve_script_budget(&used_bytes, text.len()) {
                    resolved[idx] = Some(text);
                } else {
                    eprintln!(
                        "JS: skipping inline script ({} KB, over {}KB total limit)",
                        text.len() / 1024,
                        MAX_TOTAL_SCRIPT_BYTES / 1024
                    );
                }
            }
            ScriptSource::External(src) => external_jobs.push((idx, src)),
        }
    }

    if !external_jobs.is_empty() {
        let worker_count = external_jobs.len().min(MAX_CONCURRENT_SCRIPT_FETCHES);
        let next_job = AtomicUsize::new(0);
        let results: Mutex<Vec<Option<String>>> = Mutex::new(vec![None; external_jobs.len()]);

        std::thread::scope(|scope| {
            for _ in 0..worker_count {
                scope.spawn(|| {
                    loop {
                        let job_idx = next_job.fetch_add(1, Ordering::Relaxed);
                        let Some((_, src)) = external_jobs.get(job_idx) else {
                            break;
                        };
                        let remaining = MAX_TOTAL_SCRIPT_BYTES
                            .saturating_sub(used_bytes.load(Ordering::Acquire));
                        if remaining == 0 {
                            continue;
                        }
                        let cap = remaining.min(MAX_SCRIPT_BYTES);
                        if let Some(content) =
                            fetch_external_script_capped(src, base_url, identity, cap)
                            && reserve_script_budget(&used_bytes, content.len())
                            && let Ok(mut guard) = results.lock()
                        {
                            guard[job_idx] = Some(content);
                        }
                    }
                });
            }
        });

        if let Ok(mut fetched) = results.into_inner() {
            for ((slot_idx, _), maybe_content) in external_jobs.into_iter().zip(fetched.drain(..)) {
                resolved[slot_idx] = maybe_content;
            }
        }
    }

    (nodes, resolved)
}

fn reserve_script_budget(used: &AtomicUsize, len: usize) -> bool {
    let mut current = used.load(Ordering::Acquire);
    loop {
        let Some(next) = current.checked_add(len) else {
            return false;
        };
        if next > MAX_TOTAL_SCRIPT_BYTES {
            return false;
        }
        match used.compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(observed) => current = observed,
        }
    }
}

/// The URL a script runs as: its `src` resolved against the document if it
/// has one, otherwise (inline) the document's own URL.
fn script_url(node: &crate::dom::NodePtr, base_url: Option<&str>) -> Option<String> {
    let base = base_url?;
    let src = match &*node.borrow() {
        crate::dom::Node::Element(el) => el.attributes.get("src").cloned(),
        _ => None,
    };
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

fn fetch_external_script_capped(
    source: &str,
    base_url: Option<&str>,
    identity: &Identity,
    max_bytes: usize,
) -> Option<String> {
    let base = base_url?;
    let full_url = match crate::fetch::resolve_relative_url(base, source) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("Failed to resolve script URL {source}: {e}");
            return None;
        }
    };

    log::info!(target: "aurora::net", "[NET] GET {} (script)", full_url);
    let initiator =
        crate::fetch::Initiator::resource(Some(base), crate::fetch::FetchDestination::Script);
    match crate::fetch::fetch_string_capped(&full_url, &initiator, identity, max_bytes) {
        Ok(c) => Some(c),
        Err(e) => {
            eprintln!("Failed to fetch script {full_url}: {e}");
            None
        }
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
    fetch_external_script_capped(&source, base_url, identity, MAX_SCRIPT_BYTES)
}
