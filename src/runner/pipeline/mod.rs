use super::cli::{CliOptions, env_f32};
use super::fixtures::demo_html;
use crate::blitz_document::BlitzDocument;
use crate::identity::Identity;
use crate::layout::{LayoutTree, ViewportSize};
use crate::style::StyleTree;
use std::env;

mod debug;
mod document;
mod pump;
#[cfg(test)]
mod pump_tests;
mod scripts;
#[cfg(test)]
mod tests;

pub(crate) use document::build_document;
pub(crate) use pump::BootPump;
pub(crate) use scripts::fetch_script;

pub(crate) fn run_browser(cli: CliOptions, identity: Identity) -> Result<(), String> {
    let html = load_html(cli.input_url.as_deref(), &identity)?;
    let viewport = viewport_size();
    let content_w = viewport.width as u32;
    let content_h = (viewport.height - crate::window::BROWSER_CHROME_HEIGHT).max(1.0) as u32;
    let built = build_document(
        &html,
        cli.input_url.clone(),
        identity,
        viewport,
        crate::window::BROWSER_CHROME_HEIGHT,
        cli.debug_style || cli.debug_layout,
        if will_open_window() {
            BootPump::Drain
        } else {
            BootPump::Settle
        },
    );

    print_debug_output(
        &cli,
        &built.window_input.dom,
        built.style_tree.as_ref(),
        &built.window_input.layout.borrow(),
    );
    let _ = crate::font::get_glyph_metrics('A');

    if env::var("AURORA_DEBUG_RENDER").is_ok() {
        match &built.window_input.blitz_doc {
            Some(blitz_doc) => {
                let mut blitz_doc = blitz_doc.borrow_mut();
                eprintln!(
                    "[render] hydrated first paint: {}",
                    blitz_doc.debug_summary()
                );
                let mut scene = vello::Scene::new();
                let paint_result = blitz_doc.paint_to_scene(&mut scene, content_w, content_h);
                let enc = scene.encoding();
                eprintln!(
                    "[render] paint_to_scene result={paint_result:?} encoding: paths={} draw_tags={} path_data={}",
                    enc.n_paths,
                    enc.draw_tags.len(),
                    enc.path_data.len()
                );
                eprintln!("[render] layout sizes: {}", blitz_doc.debug_layout_sizes());
            }
            None => eprintln!("[render] Blitz renderer disabled for initial document"),
        }
    }

    maybe_open_window(built.window_input)
}

fn load_html(input_url: Option<&str>, identity: &Identity) -> Result<String, String> {
    match input_url {
        Some(url) => crate::fetch::fetch_html(url, identity)
            .map_err(|error| format!("Failed to fetch {url}: {error}")),
        None => Ok(demo_html().to_string()),
    }
}

fn viewport_size() -> ViewportSize {
    ViewportSize {
        width: env_f32("AURORA_VIEWPORT_WIDTH").unwrap_or(1440.0),
        height: env_f32("AURORA_VIEWPORT_HEIGHT").unwrap_or(1024.0),
    }
}

fn print_debug_output(
    cli: &CliOptions,
    dom: &crate::dom::NodePtr,
    style_tree: Option<&StyleTree>,
    layout: &LayoutTree,
) {
    if cli.debug_dom {
        println!("{}", dom.borrow());
    }
    if cli.debug_style
        && let Some(style_tree) = style_tree
    {
        println!("{style_tree}");
    }
    if cli.debug_layout {
        println!("{layout}");
    }
}

/// Whether [`maybe_open_window`] will open a window (or a screenshot
/// surface) whose event loop then runs the page.
fn will_open_window() -> bool {
    let has_screenshot = env::var("AURORA_SCREENSHOT").is_ok();
    let is_headless = env::var("AURORA_HEADLESS").is_ok();
    let has_display = env::var("DISPLAY").is_ok() || env::var("WAYLAND_DISPLAY").is_ok();
    has_screenshot || (!is_headless && has_display)
}

fn maybe_open_window(window_input: crate::window::WindowInput) -> Result<(), String> {
    let has_screenshot = env::var("AURORA_SCREENSHOT").is_ok();
    let is_headless = env::var("AURORA_HEADLESS").is_ok();
    let has_display = env::var("DISPLAY").is_ok() || env::var("WAYLAND_DISPLAY").is_ok();

    if will_open_window() {
        if let Err(error) = crate::window::open(window_input) {
            if has_screenshot {
                return Err(error);
            }
            eprintln!("Window disabled: {error}");
            eprintln!(
                "Set AURORA_SCREENSHOT=/path/output.png for file output or AURORA_HEADLESS=1 to skip window creation."
            );
        }
    } else if !is_headless && !has_display {
        eprintln!("No display server detected; skipping window creation.");
        eprintln!("Set AURORA_SCREENSHOT=/path/output.png for file output.");
    } else {
        eprintln!("Headless mode: skipping window");
    }
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn build_hydrated_blitz_doc(
    dom: &crate::dom::NodePtr,
    base_url: Option<&str>,
    identity: &Identity,
    content_w: u32,
    content_h: u32,
) -> Option<BlitzDocument> {
    BlitzDocument::try_from_dom(dom, base_url, identity, content_w, content_h)
}
