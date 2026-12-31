//! Downloads a page's external scripts in the background, within limits.

use crate::blitz_document::TextLoad;
use crate::fetch::{FetchDestination, Initiator};
use crate::identity::Identity;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

// Scripts larger than this are skipped as a memory/time safety bound.
// V8 runs real-world bundles fine, so these budgets are sized for modern
// multi-MB sites (e.g. YouTube) rather than an interpreter-only engine.
pub(super) const MAX_SCRIPT_BYTES: usize = 16 * 1024 * 1024; // 16 MB per script
const MAX_TOTAL_SCRIPT_BYTES: usize = 32 * 1024 * 1024; // 32 MB across all scripts
const MAX_CONCURRENT_SCRIPT_FETCHES: usize = 6;

/// What is left of [`MAX_TOTAL_SCRIPT_BYTES`].
#[derive(Default)]
pub(super) struct ScriptBudget(AtomicUsize);

impl ScriptBudget {
    fn remaining(&self) -> usize {
        MAX_TOTAL_SCRIPT_BYTES.saturating_sub(self.0.load(Ordering::Acquire))
    }

    /// Whether a script of `len` bytes is within the limits. Counts it if so.
    fn reserve(&self, len: usize) -> bool {
        let add = |used: usize| {
            let used = used.checked_add(len)?;
            (used <= MAX_TOTAL_SCRIPT_BYTES).then_some(used)
        };
        len <= MAX_SCRIPT_BYTES
            && self
                .0
                .try_update(Ordering::AcqRel, Ordering::Acquire, add)
                .is_ok()
    }

    /// The text of an inline script, unless that is too long.
    pub(super) fn inline(&self, text: String) -> Option<String> {
        if self.reserve(text.len()) {
            return Some(text);
        }
        eprintln!(
            "JS: skipping inline script ({} KB, over limit)",
            text.len() / 1024
        );
        None
    }
}

/// Starts to download the scripts at `sources`, a few at a time and in that
/// order. Each arrives in a [`TextLoad`] of its own.
pub(super) fn start(
    sources: Vec<String>,
    base_url: Option<&str>,
    identity: &Identity,
    budget: &Arc<ScriptBudget>,
) -> Vec<TextLoad> {
    let loads: Vec<_> = sources.iter().map(|_| TextLoad::pending()).collect();
    let workers = sources.len().min(MAX_CONCURRENT_SCRIPT_FETCHES);
    let jobs: VecDeque<_> = sources.into_iter().zip(loads.iter().cloned()).collect();
    let jobs = Arc::new(Mutex::new(jobs));
    for _ in 0..workers {
        let jobs = Arc::clone(&jobs);
        let budget = Arc::clone(budget);
        let base_url = base_url.map(str::to_owned);
        let identity = identity.clone();
        std::thread::spawn(move || {
            let next = || {
                let mut jobs = jobs.lock().unwrap_or_else(PoisonError::into_inner);
                jobs.pop_front()
            };
            while let Some((source, load)) = next() {
                let result = fetch_within(&budget, &source, base_url.as_deref(), &identity);
                if let Err(error) = &result {
                    eprintln!("Failed to fetch script {source}: {error}");
                }
                load.finish(result);
            }
        });
    }
    loads
}

fn fetch_within(
    budget: &ScriptBudget,
    source: &str,
    base_url: Option<&str>,
    identity: &Identity,
) -> Result<String, String> {
    const OVER_LIMIT: &str = "over the limit for scripts";
    let cap = budget.remaining().min(MAX_SCRIPT_BYTES);
    if cap == 0 {
        return Err(OVER_LIMIT.into());
    }
    let content = fetch_capped(source, base_url, identity, cap)?;
    budget
        .reserve(content.len())
        .then_some(content)
        .ok_or_else(|| OVER_LIMIT.into())
}

pub(super) fn fetch_capped(
    source: &str,
    base_url: Option<&str>,
    identity: &Identity,
    max_bytes: usize,
) -> Result<String, String> {
    let base = base_url.ok_or("the page has no URL")?;
    let full_url =
        crate::fetch::resolve_relative_url(base, source).map_err(|error| error.to_string())?;
    log::info!(target: "aurora::net", "[NET] GET {full_url} (script)");
    let initiator = Initiator::resource(Some(base), FetchDestination::Script);
    crate::fetch::fetch_string_capped(&full_url, &initiator, identity, max_bytes)
        .map_err(|error| error.to_string())
}
