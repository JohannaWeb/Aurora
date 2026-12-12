use super::cli::{CliOptions, env_f32};
use super::fixtures::demo_html;
use super::images::{load_images, load_svgs};
use crate::blitz_document::BlitzDocument;
use crate::css::Stylesheet;
use crate::html::Parser;
use crate::identity::Identity;
use crate::layout::{LayoutTree, ViewportSize};
use crate::style::StyleTree;
use std::cell::RefCell;
use std::env;
use std::rc::Rc;

mod debug;
mod pump;
#[cfg(test)]
mod pump_tests;
mod scripts;
#[cfg(test)]
mod tests;

pub(crate) use scripts::{fetch_script, run_scripts};

pub(crate) fn run_browser(cli: CliOptions, identity: Identity) -> Result<(), String> {
    let html = load_html(cli.input_url.as_deref(), &identity)?;
    let base_url = cli.input_url.clone();
    let viewport = viewport_size();
    let dom = Parser::new(&html).parse_document();
    // Establish parent back-pointers for the freshly parsed tree so DOM
    // connectivity/ancestor queries are O(depth); mutations maintain them after.
    crate::dom::reparent_subtree(&dom);

    let content_viewport = ViewportSize {
        width: viewport.width,
        height: (viewport.height - crate::window::BROWSER_CHROME_HEIGHT).max(1.0),
    };
    let content_w = content_viewport.width as u32;
    let content_h = content_viewport.height as u32;
    // Build the live renderer document before script execution and share it
    // with V8 so DOM mutations can be applied directly to Blitz as they happen.
    let blitz_doc =
        BlitzDocument::try_from_dom(&dom, base_url.as_deref(), &identity, content_w, content_h)
            .map(|doc| Rc::new(RefCell::new(doc)));

    let mut runtime = run_scripts(&dom, base_url.as_deref(), &identity, blitz_doc.clone());

    let mut stylesheet = Stylesheet::from_dom(&dom, base_url.as_deref(), &identity);
    stylesheet.merge(Stylesheet::user_agent_stylesheet());
    let sync_legacy_layout = blitz_doc.is_none()
        || cli.debug_style
        || cli.debug_layout
        || matches!(
            env::var("AURORA_LEGACY_LAYOUT_SYNC").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
        );
    let (style_tree, layout, image_cache, svg_cache, media_cache) = if sync_legacy_layout {
        let style_tree = StyleTree::from_dom(&dom, &stylesheet);
        let layout = LayoutTree::from_style_tree_with_viewport(&style_tree, content_viewport);
        let image_cache = load_images(layout.root(), base_url.as_deref(), &identity);
        let svg_cache = load_svgs(layout.root(), base_url.as_deref(), &identity);
        let media_cache = crate::MediaCache::load(layout.root(), base_url.as_deref(), &identity);
        (
            Some(style_tree),
            layout,
            image_cache,
            svg_cache,
            media_cache,
        )
    } else {
        (
            None,
            LayoutTree::placeholder(content_viewport),
            crate::ImageCache::default(),
            crate::SvgCache::default(),
            crate::MediaCache::default(),
        )
    };

    let stylesheet_rc = Rc::new(RefCell::new(stylesheet));
    let viewport_rc = Rc::new(RefCell::new(viewport));
    let layout_rc = Rc::new(RefCell::new(layout));
    if let Some(runtime) = runtime.as_mut() {
        runtime.set_shared_state(
            layout_rc.clone(),
            stylesheet_rc.clone(),
            viewport_rc.clone(),
        );
        runtime.clear_dirty_bits();
    }

    print_debug_output(&cli, &dom, style_tree.as_ref(), &layout_rc.borrow());
    let _ = crate::font::get_glyph_metrics('A');

    if env::var("AURORA_DEBUG_RENDER").is_ok() {
        match &blitz_doc {
            Some(blitz_doc) => {
                let mut blitz_doc = blitz_doc.borrow_mut();
                eprintln!(
                    "[render] hydrated first paint: {}",
                    blitz_doc.debug_summary()
                );
                // TEMP: exercise the same paint the live window does, to see if
                // it panics (→ white page) or produces an empty scene.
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

    maybe_open_window(
        dom,
        stylesheet_rc,
        base_url,
        identity,
        viewport_rc,
        layout_rc,
        image_cache,
        svg_cache,
        media_cache,
        runtime,
        blitz_doc,
    )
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

#[allow(clippy::too_many_arguments)]
fn maybe_open_window(
    dom: crate::dom::NodePtr,
    stylesheet: Rc<RefCell<Stylesheet>>,
    base_url: Option<String>,
    identity: Identity,
    viewport: Rc<RefCell<ViewportSize>>,
    layout: Rc<RefCell<LayoutTree>>,
    images: crate::ImageCache,
    svgs: crate::SvgCache,
    media: crate::MediaCache,
    runtime: Option<Box<dyn crate::js_engine::JsRuntime>>,
    blitz_doc: Option<Rc<RefCell<BlitzDocument>>>,
) -> Result<(), String> {
    let has_screenshot = env::var("AURORA_SCREENSHOT").is_ok();
    let is_headless = env::var("AURORA_HEADLESS").is_ok();
    let has_display = env::var("DISPLAY").is_ok() || env::var("WAYLAND_DISPLAY").is_ok();

    if has_screenshot || (!is_headless && has_display) {
        let window_input = crate::window::WindowInput {
            dom,
            stylesheet,
            base_url,
            identity,
            viewport,
            layout,
            images,
            svgs,
            media,
            runtime,
            blitz_doc,
            needs_reflow: false,
            blitz_snapshot_dirty: false,
            pending_snapshot_rebuild_reason: None,
            pending_snapshot_rebuild_source: None,
            snapshot_rebuild_count: 0,
            consecutive_snapshot_rebuilds: 0,
            last_snapshot_rebuild_reason: None,
            last_snapshot_rebuild_source: None,
            last_snapshot_rebuild_op_id: None,
            #[cfg(debug_assertions)]
            snapshot_rebuild_events: std::collections::VecDeque::new(),
        };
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
