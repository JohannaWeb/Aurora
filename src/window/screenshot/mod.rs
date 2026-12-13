mod chrome;
mod color;
mod layout;
mod primitives;
mod scrollbar;
mod text;

use super::BROWSER_CHROME_HEIGHT;
use super::input::WindowInput;
use crate::blitz_document::PaintResult;
use crate::layout::{LayoutTree, ViewportSize};
use crate::render::SnapshotRebuildReason;
use crate::style::StyleTree;
use anyrender::ImageRenderer;
use anyrender_vello::VelloImageRenderer;
use image::{ImageBuffer, Rgba};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Instant;

pub(super) type ScreenshotImage = ImageBuffer<Rgba<u8>, Vec<u8>>;

pub(super) fn render_to_file(mut input: WindowInput, path: &str) -> Result<(), String> {
    eprintln!("Rendering to PNG: {}", path);
    let width = env_u32("AURORA_SCREENSHOT_WIDTH")
        .or_else(|| env_u32("AURORA_VIEWPORT_WIDTH"))
        .unwrap_or(1200);
    let height = env_u32("AURORA_SCREENSHOT_HEIGHT")
        .or_else(|| env_u32("AURORA_VIEWPORT_HEIGHT"))
        .unwrap_or(1024);
    if width == 0 || height == 0 {
        return Err(format!("invalid screenshot dimensions: {width}x{height}"));
    }

    wait_for_critical_resources(&input);
    flush_ready_frame_tasks(&mut input, width, height);
    wait_for_loads(&mut input, width, height);
    if let Some(runtime) = input.runtime.as_mut() {
        let _ = runtime.advance_media(crate::clock::now());
    }
    // Paint where page script scrolled to (for example a probe's scrollTo).
    let scroll_y = input
        .runtime
        .as_mut()
        .and_then(|runtime| runtime.take_scroll_request())
        .map_or(0.0, |(_, y)| y);

    let mut img = ImageBuffer::new(width, height);
    for pixel in img.pixels_mut() {
        *pixel = Rgba([255, 255, 255, 255]);
    }

    let chrome_offset = BROWSER_CHROME_HEIGHT.round() as i32;
    let rendered_with_blitz = input
        .blitz_doc
        .as_ref()
        .map(|blitz_doc| {
            blitz_doc.borrow_mut().set_scroll_y(scroll_y);
            render_blitz_content(blitz_doc, width, height, &mut img, chrome_offset)
        })
        .unwrap_or(false);
    if !rendered_with_blitz {
        // When Blitz was enabled at startup, `input.layout` may still be a
        // placeholder; compute a real legacy layout on demand before falling back.
        let content_viewport = ViewportSize {
            width: width as f32,
            height: (height as f32 - BROWSER_CHROME_HEIGHT).max(1.0),
        };
        let stylesheet = input.stylesheet.borrow();
        let style_tree = StyleTree::from_dom(&input.dom, &stylesheet);
        let fallback_layout =
            LayoutTree::from_style_tree_with_viewport(&style_tree, content_viewport);
        layout::render_layout_with_text(&fallback_layout, &mut img, 0, chrome_offset);
        scrollbar::render_scrollbars(fallback_layout.root(), &mut img, 0, chrome_offset);
    }
    chrome::render_browser_chrome(
        &mut img,
        width,
        &input.display_url(),
        &input.dom,
        &input.identity,
    );

    img.save(path)
        .map_err(|e| format!("failed to save screenshot to {path}: {e}"))?;
    eprintln!("Screenshot saved to {}", path);
    Ok(())
}

fn render_blitz_content(
    blitz_doc: &std::rc::Rc<std::cell::RefCell<crate::blitz_document::BlitzDocument>>,
    width: u32,
    height: u32,
    img: &mut ScreenshotImage,
    chrome_offset: i32,
) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        let content_height = height
            .saturating_sub(BROWSER_CHROME_HEIGHT.round() as u32)
            .max(1);
        blitz_doc
            .borrow_mut()
            .materialize_video_frames_to_cpu_rgba();
        let mut renderer = VelloImageRenderer::new(width, content_height);
        let mut content = Vec::new();
        let mut paint_result = PaintResult::FailedRecoverable;
        renderer.render_to_vec(
            |painter| {
                paint_result = blitz_doc
                    .borrow_mut()
                    .paint_with(painter, width, content_height);
            },
            &mut content,
        );
        match paint_result {
            PaintResult::PaintedCurrentFrame => {
                blit_rgba(&content, width, content_height, img, 0, chrome_offset);
                true
            }
            PaintResult::PreservedLastGoodFrame
            | PaintResult::FailedRecoverable
            | PaintResult::FailedUnhealthy => {
                log::warn!(
                    target: "aurora::render",
                    "screenshot Blitz paint did not produce a current frame: {paint_result:?}"
                );
                false
            }
        }
    }))
    .unwrap_or(false)
}

fn blit_rgba(
    src: &[u8],
    src_width: u32,
    src_height: u32,
    dst: &mut ScreenshotImage,
    dst_x: i32,
    dst_y: i32,
) {
    for y in 0..src_height {
        for x in 0..src_width {
            let target_x = dst_x + x as i32;
            let target_y = dst_y + y as i32;
            if target_x < 0
                || target_y < 0
                || target_x >= dst.width() as i32
                || target_y >= dst.height() as i32
            {
                continue;
            }
            let idx = ((y * src_width + x) * 4) as usize;
            if idx + 3 < src.len() {
                dst.put_pixel(
                    target_x as u32,
                    target_y as u32,
                    Rgba([src[idx], src[idx + 1], src[idx + 2], src[idx + 3]]),
                );
            }
        }
    }
}

fn env_u32(name: &str) -> Option<u32> {
    std::env::var(name).ok()?.parse::<u32>().ok()
}

/// A browser holds first paint for render-blocking stylesheets; a one-shot
/// screenshot must too, or large sheets (YouTube's ~3MB component CSS) land
/// after the capture and the page is painted with only its inline styles.
/// Bounded by `AURORA_SCREENSHOT_RESOURCE_TIMEOUT_MS` (default 15s).
fn wait_for_critical_resources(input: &WindowInput) {
    let Some(blitz_doc) = input.blitz_doc.as_ref() else {
        return;
    };
    let timeout = std::time::Duration::from_millis(
        env_u32("AURORA_SCREENSHOT_RESOURCE_TIMEOUT_MS").unwrap_or(15_000) as u64,
    );
    let started = Instant::now();
    loop {
        // Resolving drains finished loads into the document.
        let pending = {
            let mut doc = blitz_doc.borrow_mut();
            let _ = doc.perform_layout();
            doc.has_pending_critical_resources()
        };
        if !pending || started.elapsed() >= timeout {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

/// Waits for the images and scripts page script is loading, so their `load`
/// handlers (which often make images visible) and the scripts run before the
/// capture. Same bound as stylesheets.
fn has_pending_loads_or_resources(input: &WindowInput) -> bool {
    input
        .runtime
        .as_ref()
        .is_some_and(|runtime| runtime.has_pending_loads())
        || input.blitz_doc.as_ref().is_some_and(|doc| {
            let doc = doc.borrow();
            doc.has_pending_resources() || doc.has_delivered_resources()
        })
}

fn wait_for_loads(input: &mut WindowInput, width: u32, height: u32) {
    let timeout = std::time::Duration::from_millis(
        env_u32("AURORA_SCREENSHOT_RESOURCE_TIMEOUT_MS").unwrap_or(15_000) as u64,
    );
    let started = Instant::now();
    while has_pending_loads_or_resources(input) && started.elapsed() < timeout {
        std::thread::sleep(std::time::Duration::from_millis(25));
        flush_ready_frame_tasks(input, width, height);
    }
}

fn flush_ready_frame_tasks(input: &mut WindowInput, width: u32, height: u32) {
    let frames = env_u32("AURORA_SCREENSHOT_FRAMES").unwrap_or(4).min(60);
    let mut scheduler = crate::runner::event_loop::FrameScheduler::new(crate::clock::now());
    for _ in 0..frames {
        let (needs_reflow, media_updated) = {
            let Some(runtime) = input.runtime.as_mut() else {
                return;
            };
            let now = crate::clock::now();
            let outcome = scheduler.run_turn(
                now,
                runtime.as_mut(),
                true,
                |rt| rt.perform_style_and_layout(),
                |_| false,
            );
            let media = outcome.media_advanced || runtime.advance_media(now);
            (outcome.needs_reflow, media)
        };
        let needs_reflow = needs_reflow
            || input
                .blitz_doc
                .as_ref()
                .is_some_and(|doc| doc.borrow().has_delivered_resources());
        if needs_reflow {
            if input.blitz_doc.is_none() {
                input.mark_blitz_snapshot_dirty(SnapshotRebuildReason::MissingMapping);
            }
            input.reflow(width, height);
            // Re-upload any active video frame in case reflow rebuilt the Blitz snapshot.
            if let Some(runtime) = input.runtime.as_mut() {
                let _ = runtime.advance_media(crate::clock::now());
            }
        } else if media_updated {
            // Dimension change on first frame may have marked Blitz dirty without a legacy reflow.
            if let Some(doc) = input.blitz_doc.as_ref() {
                let _ = doc.borrow_mut().perform_layout();
            }
        }
        match input.runtime.as_ref() {
            Some(runtime) if runtime.has_ready_work(crate::clock::now()) => {}
            _ => return,
        }
    }
}
