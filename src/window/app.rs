use std::sync::Arc;
use std::time::{Duration, Instant};
use vello::kurbo::Affine;
use vello::peniko::{Color, Fill};
use vello::util::{RenderContext, RenderSurface};
use vello::{Renderer, RendererOptions, Scene, wgpu};
use winit::window::Window;

use super::BROWSER_CHROME_HEIGHT;
use super::chrome::{ChromeProps, ChromeRenderer};
use super::input::WindowInput;
use crate::blitz_document::PaintResult;
use crate::render::SnapshotRebuildReason;
use crate::media::gpu_yuv::GpuVideoCompositor;
use crate::runner::event_loop::FrameScheduler;

pub(super) struct PendingNavigation {
    pub(super) generation: u64,
    pub(super) url: String,
    pub(super) scroll_y: f64,
    pub(super) receiver: std::sync::mpsc::Receiver<Result<String, String>>,
}

/// One browser tab: its page state plus per-tab view state. Each tab owns its
/// own JS runtime (and thus its own V8 isolate); `V8Runtime` keeps isolates
/// un-entered at rest, so tabs can be closed (dropped) in any order.
pub(super) struct Tab {
    pub(super) input: WindowInput,
    pub(super) scheduler: FrameScheduler,
    pub(super) scroll_y: f64,
    pub(super) history: super::session_history::SessionHistory,
    pub(super) nav_generation: u64,
    pub(super) pending_navigation: Option<PendingNavigation>,
    frame_cache: LastGoodSceneState,
    /// Cached chrome tab label and DOM telemetry so 30/60fps video playback
    /// does not walk thousands of DOM nodes on every frame.
    chrome_label: String,
    chrome_diagnostics: String,
    pub(super) chrome_dirty: bool,
    /// Cached Blitz content scene keyed by `(blitz_doc_ptr, width, height, scroll_y_bits, layout_gen)`
    /// so steady-state GPU video frames skip `blitz_paint::paint_scene` completely.
    cached_content_scene: Option<Scene>,
    cached_content_key: Option<(usize, u32, u32, u64, u64)>,
}

impl Tab {
    pub(super) fn new(input: WindowInput) -> Self {
        Self {
            history: super::session_history::SessionHistory::new(input.base_url.as_deref()),
            scheduler: FrameScheduler::new(crate::clock::now()),
            input,
            scroll_y: 0.0,
            nav_generation: 0,
            pending_navigation: None,
            frame_cache: LastGoodSceneState::default(),
            chrome_label: String::new(),
            chrome_diagnostics: String::new(),
            chrome_dirty: true,
            cached_content_scene: None,
            cached_content_key: None,
        }
    }
}

pub(super) struct AuroraApp {
    /// Open tabs; never empty. Only the active tab is ticked and painted —
    /// background tabs are effectively suspended until re-activated.
    pub(super) tabs: Vec<Tab>,
    pub(super) active: usize,
    /// URL of the initial page, offered as a link on new-tab pages.
    home_url: Option<String>,
    pub(super) context: RenderContext,
    pub(super) renderers: Vec<Option<Renderer>>,
    pub(super) gpu_video: Vec<Option<GpuVideoCompositor>>,
    pub(super) surface: Option<RenderSurface<'static>>,
    pub(super) window: Option<Arc<Window>>,
    pub(super) mouse_x: f64,
    pub(super) mouse_y: f64,
    pub(super) modifiers: winit::keyboard::ModifiersState,
    pub(super) chrome: ChromeRenderer,
    /// `Some(buffer)` while the address bar has keyboard focus. Window-level
    /// rather than per-tab: switching tabs drops an in-progress edit, like
    /// mainstream browsers.
    pub(super) url_edit: Option<String>,
    /// Active tab index, DOM node, and client coordinates where a primary press landed.
    pub(super) pressed_page_target: Option<(usize, crate::dom::NodePtr, f32, f32)>,
    /// True while the window is in borderless fullscreen (via Fullscreen API or F11).
    pub(super) fullscreen: bool,
}

impl AuroraApp {
    pub(super) fn new(input: WindowInput) -> Self {
        let home_url = input.base_url.clone();
        Self {
            tabs: vec![Tab::new(input)],
            active: 0,
            home_url,
            context: RenderContext::new(),
            renderers: Vec::new(),
            gpu_video: Vec::new(),
            surface: None,
            window: None,
            mouse_x: 0.0,
            mouse_y: 0.0,
            modifiers: winit::keyboard::ModifiersState::default(),
            chrome: ChromeRenderer::default(),
            url_edit: None,
            pressed_page_target: None,
            fullscreen: false,
        }
    }

    pub(super) fn chrome_height(&self) -> f32 {
        if self.fullscreen {
            0.0
        } else {
            BROWSER_CHROME_HEIGHT
        }
    }

    pub(super) fn set_fullscreen(&mut self, enter: bool) {
        if self.fullscreen == enter {
            return;
        }
        self.fullscreen = enter;
        if enter {
            self.url_edit = None;
        }
        if let Some(window) = &self.window {
            let mode = enter.then_some(winit::window::Fullscreen::Borderless(None));
            window.set_fullscreen(mode);
        }
        self.tab_mut().cached_content_key = None;
        self.tab_mut().chrome_dirty = true;
        if let Some(surface) = self.surface.as_ref() {
            let (w, h) = (surface.config.width, surface.config.height);
            self.reflow(w, h);
        }
        self.request_redraw();
    }

    pub(super) fn sync_fullscreen(&mut self) {
        let req = self
            .input_mut()
            .runtime
            .as_mut()
            .and_then(|rt| rt.take_fullscreen_request());
        if let Some(enter) = req {
            self.set_fullscreen(enter);
        }
    }

    pub(super) fn exit_fullscreen_for_navigation_or_tab_switch(&mut self) {
        if !self.fullscreen {
            return;
        }
        if let Some(rt) = self.input_mut().runtime.as_mut() {
            rt.exit_fullscreen();
        }
        self.set_fullscreen(false);
    }

    pub(super) fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub(super) fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub(super) fn input(&self) -> &WindowInput {
        &self.tabs[self.active].input
    }

    pub(super) fn input_mut(&mut self) -> &mut WindowInput {
        &mut self.tabs[self.active].input
    }

    /// Open a new tab showing the built-in new-tab page and make it active.
    /// The address bar starts focused so a URL can be typed immediately.
    pub(super) fn open_new_tab(&mut self) {
        let viewport = *self.input().viewport.borrow();
        let input = WindowInput::blank(
            self.input().identity.clone(),
            viewport,
            self.home_url.as_deref(),
        );
        self.tabs.push(Tab::new(input));
        self.activate_tab(self.tabs.len() - 1);
        self.url_edit = Some(String::new());
    }

    /// Close a tab. Returns false when the last tab was closed, i.e. the
    /// caller should exit the app. Tabs drop in click order, not creation
    /// order — the V8 isolate lifecycle explicitly supports this.
    pub(super) fn close_tab(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return true;
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            return false;
        }
        // Closing a tab left of the active one shifts the active tab down by
        // one; closing the active tab itself falls through to its right
        // neighbour (or the new last tab).
        let next = if index < self.active {
            self.active - 1
        } else {
            self.active
        };
        self.activate_tab(next.min(self.tabs.len() - 1));
        true
    }

    pub(super) fn activate_tab(&mut self, index: usize) {
        self.exit_fullscreen_for_navigation_or_tab_switch();
        self.url_edit = None;
        self.pressed_page_target = None;
        self.active = index.min(self.tabs.len() - 1);
        // The window may have been resized while this tab was inactive;
        // reflow against the real surface size, not the tab's stale viewport.
        if let Some(surface) = self.surface.as_ref() {
            let (w, h) = (surface.config.width, surface.config.height);
            self.reflow(w, h);
        }
    }

    pub(super) fn cycle_tab(&mut self, backwards: bool) {
        let len = self.tabs.len();
        if len < 2 {
            return;
        }
        let next = if backwards {
            (self.active + len - 1) % len
        } else {
            (self.active + 1) % len
        };
        self.activate_tab(next);
    }

    pub(super) fn reflow(&mut self, width: u32, height: u32) {
        let chrome_height = self.chrome_height();
        self.tab_mut().chrome_dirty = true;
        self.input_mut().reflow_with_chrome(width, height, chrome_height);
    }

    pub(super) fn begin_navigation(&mut self, url: &str, scroll_y: f64) {
        let identity = self.input().identity.clone();
        let tab = self.tab_mut();
        tab.nav_generation = tab.nav_generation.wrapping_add(1);
        let generation = tab.nav_generation;
        let (tx, rx) = std::sync::mpsc::channel();
        tab.pending_navigation = Some(PendingNavigation {
            generation,
            url: url.to_string(),
            scroll_y,
            receiver: rx,
        });
        let url_owned = url.to_string();
        if crate::fetch::replay::start_time_ms().is_some() {
            let result = crate::fetch::fetch_html(&url_owned, &identity).map_err(|e| e.to_string());
            let _ = tx.send(result);
            self.poll_pending_navigation();
        } else {
            let _ = std::thread::Builder::new()
                .name("aurora-nav-fetch".to_string())
                .spawn(move || {
                    let result =
                        crate::fetch::fetch_html(&url_owned, &identity).map_err(|e| e.to_string());
                    let _ = tx.send(result);
                });
        }
    }

    /// Check whether the active tab's off-thread navigation fetch finished,
    /// discarding stale responses whose generation no longer matches.
    pub(super) fn poll_pending_navigation(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError;
        let received = {
            let Some(pending) = self.tabs[self.active].pending_navigation.as_ref() else {
                return false;
            };
            match pending.receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => None,
            }
        };
        let Some(pending) = self.tabs[self.active].pending_navigation.take() else {
            return false;
        };
        if pending.generation != self.tabs[self.active].nav_generation {
            return false;
        }
        match received {
            Some(Ok(html)) => {
                let chrome_height = self.chrome_height();
                self.input_mut()
                    .commit_html(&pending.url, &html, chrome_height);
                let (before, after) = self.tab().history.around();
                if let Some(runtime) = self.input_mut().runtime.as_mut() {
                    runtime.set_session_history_around(before, after);
                }
                let tab = self.tab_mut();
                tab.scroll_y = pending.scroll_y;
                tab.chrome_dirty = true;
                tab.cached_content_key = None;
                if let Some(doc) = self.input().blitz_doc.as_ref() {
                    doc.borrow_mut().set_scroll_y(pending.scroll_y);
                }
                true
            }
            Some(Err(error)) => {
                eprintln!("Failed to navigate to {}: {}", pending.url, error);
                false
            }
            None => false,
        }
    }

    pub(super) fn run_frame_tasks(&mut self) -> bool {
        let nav_committed = self.poll_pending_navigation();
        let now = crate::clock::now();
        let scroll_y = self.tab().scroll_y;
        let input = self.input_mut();
        let mut needs_reflow = input.needs_reflow;
        let mut runtime_dirtied_blitz = false;
        // Where page script scrolled to, between frames or during this one.
        let mut scrolled_to = None;

        let mut media_advanced = false;
        let tab = &mut self.tabs[self.active];
        if let Some(runtime) = tab.input.runtime.as_mut() {
            scrolled_to = runtime.take_scroll_request();
            let (_, y) = scrolled_to.unwrap_or((0.0, scroll_y));
            runtime.set_scroll_position(0.0, y);
            let outcome = tab.scheduler.run_turn(
                now,
                runtime.as_mut(),
                false,
                |rt| rt.perform_style_and_layout(),
                |_| false,
            );
            media_advanced = outcome.media_advanced
                || (runtime.has_active_media() && runtime.advance_media(now));
            if outcome.needs_reflow {
                runtime_dirtied_blitz = true;
                needs_reflow = true;
            }
            scrolled_to = runtime.take_scroll_request().or(scrolled_to);
        }
        let input = self.input_mut();
        if runtime_dirtied_blitz && input.blitz_doc.is_none() {
            input.mark_blitz_snapshot_dirty(SnapshotRebuildReason::MissingMapping);
        }
        if let Some((_, y)) = scrolled_to {
            self.tab_mut().scroll_y = y;
        }

        let blitz_delivered = self
            .input()
            .blitz_doc
            .as_ref()
            .is_some_and(|doc| doc.borrow().has_delivered_resources());
        let needs_redraw = self.input_mut().media.update()
            || media_advanced
            || scrolled_to.is_some()
            || blitz_delivered;
        if needs_reflow || blitz_delivered {
            self.perform_sync_reflow();
        }
        let prev_fs = self.fullscreen;
        self.sync_fullscreen();
        needs_reflow || needs_redraw || nav_committed || self.fullscreen != prev_fs
    }

    /// Forces a synchronous reflow of both supported workflows.
    ///
    /// This is intentionally dual-path: the live renderer paints through Blitz DOM
    /// and Blitz Paint, while the legacy LayoutTree remains the source for tests,
    /// screenshots, JS layout accessors, and current hit testing.
    pub(super) fn perform_sync_reflow(&mut self) {
        let viewport = *self.input().viewport.borrow();
        self.reflow(viewport.width as u32, viewport.height as u32);
    }

    pub(super) fn next_runtime_deadline(&self) -> Option<Instant> {
        let input = self.input();
        let blitz_delivered = input
            .blitz_doc
            .as_ref()
            .is_some_and(|doc| doc.borrow().has_delivered_resources());
        if blitz_delivered {
            return Some(crate::clock::now());
        }
        let blitz_pending = input
            .blitz_doc
            .as_ref()
            .is_some_and(|doc| doc.borrow().has_pending_resources());
        let now = crate::clock::now();
        let tab = self.tab();
        let runtime_deadline = input.runtime.as_ref().and_then(|runtime| {
            tab.scheduler
                .next_deadline(now, runtime.as_ref(), Duration::from_millis(16))
        });
        let blitz_deadline = blitz_pending.then(|| now + Duration::from_millis(16));
        let nav_deadline = tab
            .pending_navigation
            .is_some()
            .then(|| now + Duration::from_millis(8));
        [runtime_deadline, blitz_deadline, nav_deadline]
            .into_iter()
            .flatten()
            .min()
    }

    pub(super) fn render(&mut self) {
        // Extract what we need from surface before any mutable borrows of self.
        let (width, height, dev_id) = {
            let Some(s) = self.surface.as_ref() else {
                return; // nothing to render before the surface is configured
            };
            (s.config.width, s.config.height, s.dev_id)
        };

        let mut scene = Scene::new();
        paint_content_layer(self, &mut scene, width, height);
        if !self.fullscreen {
            let chrome_props = self.chrome_props();
            let identity = self.input().identity.clone();
            self.chrome
                .paint(&mut scene, width, chrome_props, &identity);
        }

        let (pending_video, active_video_ids) = self
            .input()
            .blitz_doc
            .as_ref()
            .map(|doc| {
                let mut d = doc.borrow_mut();
                (d.take_pending_gpu_video_frames(), d.active_video_blob_ids())
            })
            .unwrap_or_default();

        let Some(surface) = self.surface.as_ref() else {
            return;
        };
        let device_handle = &self.context.devices[dev_id];
        let surface_texture = match surface.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            _ => return, // timeout / occluded / outdated / lost — skip frame
        };
        let render_params = vello::RenderParams {
            base_color: Color::WHITE,
            // Analytical area AA is 2-4x faster on GPU than Msaa16 during video playback.
            antialiasing_method: vello::AaConfig::Area,
            width,
            height,
        };

        let renderer = renderer_for_surface(&mut self.renderers, dev_id, &device_handle.device);
        if self.gpu_video.len() <= dev_id {
            self.gpu_video.resize_with(dev_id + 1, || None);
        }
        let gpu_video = self.gpu_video[dev_id].get_or_insert_with(GpuVideoCompositor::default);
        gpu_video.retain_handles(renderer, &active_video_ids);
        gpu_video.upload_frames(
            &device_handle.device,
            &device_handle.queue,
            renderer,
            pending_video,
        );

        renderer
            .render_to_texture(
                &device_handle.device,
                &device_handle.queue,
                &scene,
                &surface.target_view,
                &render_params,
            )
            .expect("failed to render to texture");

        let mut encoder = device_handle
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        surface.blitter.copy(
            &device_handle.device,
            &mut encoder,
            &surface.target_view,
            &surface_texture
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default()),
        );
        device_handle
            .queue
            .submit(std::iter::once(encoder.finish()));
        device_handle.queue.present(surface_texture);
    }

    /// Chrome props for the live window: every tab's label plus the active
    /// tab's URL, telemetry, and identity. Refreshes DOM-walked labels and
    /// node counters only for tabs marked `chrome_dirty`.
    fn chrome_props(&mut self) -> ChromeProps {
        for tab in &mut self.tabs {
            if tab.chrome_dirty {
                let url = tab.input.display_url();
                tab.chrome_label = super::chrome::tab_label(&url, &tab.input.dom);
                tab.chrome_diagnostics = ChromeProps::diagnostics_for_dom(&tab.input.dom);
                tab.chrome_dirty = false;
            }
        }
        let labels = self.tabs.iter().map(|tab| tab.chrome_label.clone()).collect();
        let active_tab = &self.tabs[self.active];
        let url = active_tab.input.display_url();
        let mut props = ChromeProps::from_cached_tabs(
            &url,
            active_tab.chrome_diagnostics.clone(),
            &active_tab.input.identity,
            labels,
            self.active,
        );
        props.url_edit = self.url_edit.clone();
        props
    }

    fn handle_content_paint_failure(
        &mut self,
        paint_result: PaintResult,
        content_scene: &mut Scene,
        width: u32,
        content_height: u32,
    ) -> PaintResult {
        let tab = &mut self.tabs[self.active];
        tab.input
            .mark_blitz_snapshot_dirty(SnapshotRebuildReason::PaintFailure);
        tab.input.needs_reflow = true;
        let effective_result =
            tab.frame_cache
                .finish_failed_paint(paint_result, content_scene, width, content_height);
        if matches!(effective_result, PaintResult::PreservedLastGoodFrame) {
            log::warn!(
                "Preserving last successful Blitz content frame after paint failure: consecutive_failures={} last_successful_paint_time={:?}",
                tab.frame_cache.consecutive_paint_failures,
                tab.frame_cache.last_successful_paint_time
            );
        }
        effective_result
    }
}

#[derive(Default)]
struct LastGoodSceneState {
    last_good_scene: Option<Scene>,
    last_good_scene_size: Option<(u32, u32)>,
    last_successful_paint_time: Option<Instant>,
    consecutive_paint_failures: u32,
}

impl LastGoodSceneState {
    fn record_successful_paint(
        &mut self,
        scene: &Scene,
        width: u32,
        height: u32,
        painted_at: Instant,
    ) {
        let needs_snapshot = self.last_good_scene.is_none()
            || self.last_good_scene_size != Some((width, height))
            || self
                .last_successful_paint_time
                .is_none_or(|t| painted_at.saturating_duration_since(t) >= Duration::from_secs(1));
        if needs_snapshot {
            self.last_good_scene = Some(scene.clone());
            self.last_good_scene_size = Some((width, height));
            self.last_successful_paint_time = Some(painted_at);
        }
        self.consecutive_paint_failures = 0;
    }

    fn finish_failed_paint(
        &mut self,
        paint_result: PaintResult,
        scene: &mut Scene,
        width: u32,
        height: u32,
    ) -> PaintResult {
        debug_assert!(matches!(
            paint_result,
            PaintResult::FailedRecoverable | PaintResult::FailedUnhealthy
        ));
        self.consecutive_paint_failures += 1;

        if matches!(paint_result, PaintResult::FailedRecoverable)
            && self.last_good_scene_size == Some((width, height))
            && let Some(last_good_scene) = self.last_good_scene.clone()
        {
            *scene = last_good_scene;
            return PaintResult::PreservedLastGoodFrame;
        }

        *scene = Scene::new();
        paint_result
    }
}

fn renderer_for_surface<'a>(
    renderers: &'a mut [Option<Renderer>],
    dev_id: usize,
    device: &wgpu::Device,
) -> &'a mut Renderer {
    renderers[dev_id].get_or_insert_with(|| {
        Renderer::new(
            device,
            RendererOptions {
                use_cpu: false,
                antialiasing_support: vello::AaSupport::all(),
                num_init_threads: None,
                pipeline_cache: None,
            },
        )
        .expect("failed to create vello renderer")
    })
}

fn paint_content_layer(app: &mut AuroraApp, scene: &mut Scene, width: u32, height: u32) {
    let chrome_h = app.chrome_height();
    let content_top = chrome_h as f64;
    let content_height = (height as f32 - chrome_h).max(1.0) as u32;
    // The clip only needs to keep content from painting up into the chrome, so
    // it matters vertically (top = content_top). Pulling the left/right edges a
    // hair outside the viewport keeps the content's x=0 column off the clip's
    // antialiased boundary, which was shaving the left edge of the page.
    scene.push_layer(
        Fill::NonZero,
        vello::peniko::BlendMode::default(),
        1.0,
        Affine::IDENTITY,
        &vello::kurbo::Rect::new(-2.0, content_top, width as f64 + 2.0, height as f64),
    );
    if let Some(blitz_doc) = app.input().blitz_doc.as_ref().cloned() {
        let scroll_y = app.tab().scroll_y;
        let doc_ptr = std::rc::Rc::as_ptr(&blitz_doc) as usize;
        let (needs_repaint, layout_gen) = {
            let d = blitz_doc.borrow();
            (d.needs_repaint(), d.layout_generation())
        };
        let cache_key = (doc_ptr, width, content_height, scroll_y.to_bits(), layout_gen);
        if !needs_repaint
            && app.tab().cached_content_key == Some(cache_key)
            && let Some(cached) = app.tab().cached_content_scene.as_ref()
        {
            scene.append(cached, Some(Affine::translate((0.0, content_top))));
            scene.pop_layer();
            return;
        }

        let mut content_scene = Scene::new();
        let (paint_result, post_layout_gen) = {
            let mut blitz_doc = blitz_doc.borrow_mut();
            blitz_doc.set_scroll_y(scroll_y);
            let res = blitz_doc.paint_to_scene(&mut content_scene, width, content_height);
            (res, blitz_doc.layout_generation())
        };
        match paint_result {
            PaintResult::PaintedCurrentFrame => {
                let post_key = (
                    doc_ptr,
                    width,
                    content_height,
                    scroll_y.to_bits(),
                    post_layout_gen,
                );
                app.tab_mut().frame_cache.record_successful_paint(
                    &content_scene,
                    width,
                    content_height,
                    Instant::now(),
                );
                app.tab_mut().cached_content_key = Some(post_key);
                app.tab_mut().cached_content_scene = Some(content_scene.clone());
            }
            PaintResult::PreservedLastGoodFrame => {}
            PaintResult::FailedRecoverable | PaintResult::FailedUnhealthy => {
                app.tab_mut().cached_content_key = None;
                let _effective_result = app.handle_content_paint_failure(
                    paint_result,
                    &mut content_scene,
                    width,
                    content_height,
                );
            }
        }
        scene.append(
            &content_scene,
            Some(Affine::translate((0.0, content_top))),
        );
    }
    scene.pop_layer();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::Stylesheet;
    use crate::identity::{Capabilities, Identity, IdentityKind};
    use crate::layout::{LayoutTree, ViewportSize};
    use crate::media::MediaCache;
    use crate::style::StyleTree;
    use std::cell::RefCell;
    use std::rc::Rc;
    use vello::kurbo::Rect;

    fn scene_with_rect() -> Scene {
        let mut scene = Scene::new();
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::BLACK,
            None,
            &Rect::new(0.0, 0.0, 10.0, 10.0),
        );
        scene
    }

    fn test_identity() -> Identity {
        Identity::new(
            "did:aurora:test",
            "Aurora Test",
            IdentityKind::Agent,
            Capabilities::all(),
        )
    }

    fn test_input() -> WindowInput {
        let dom = crate::html::Parser::new("<html><body><p id='item'>hello</p></body></html>")
            .parse_document();
        crate::dom::reparent_subtree(&dom);
        let identity = test_identity();
        let mut stylesheet = Stylesheet::from_dom(&dom, None, &identity);
        stylesheet.merge(Stylesheet::user_agent_stylesheet());
        let style_tree = StyleTree::from_dom(&dom, &stylesheet);
        let viewport = ViewportSize {
            width: 800.0,
            height: 600.0,
        };
        let layout = LayoutTree::from_style_tree_with_viewport(&style_tree, viewport);

        WindowInput {
            dom,
            stylesheet: Rc::new(RefCell::new(stylesheet)),
            base_url: None,
            identity,
            viewport: Rc::new(RefCell::new(viewport)),
            layout: Rc::new(RefCell::new(layout)),
            images: crate::ImageCache::default(),
            svgs: crate::SvgCache::default(),
            media: MediaCache::default(),
            runtime: None,
            blitz_doc: None,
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
        }
    }

    #[test]
    fn last_good_scene_records_successful_paint() {
        let mut state = LastGoodSceneState::default();
        let scene = scene_with_rect();
        let painted_at = Instant::now();

        state.record_successful_paint(&scene, 800, 540, painted_at);

        assert!(state.last_good_scene.is_some());
        assert_eq!(state.last_good_scene_size, Some((800, 540)));
        assert_eq!(state.last_successful_paint_time, Some(painted_at));
        assert_eq!(state.consecutive_paint_failures, 0);
    }

    #[test]
    fn recoverable_failure_preserves_matching_last_good_scene() {
        let mut state = LastGoodSceneState::default();
        let scene = scene_with_rect();
        state.record_successful_paint(&scene, 800, 540, Instant::now());
        let mut failed_scene = Scene::new();

        let result =
            state.finish_failed_paint(PaintResult::FailedRecoverable, &mut failed_scene, 800, 540);

        assert_eq!(result, PaintResult::PreservedLastGoodFrame);
        assert_eq!(state.consecutive_paint_failures, 1);
        assert_eq!(
            failed_scene.encoding().n_paths,
            scene.encoding().n_paths,
            "preserved scene should replace the failed frame"
        );
    }

    #[test]
    fn recoverable_failure_without_matching_size_clears_failed_scene() {
        let mut state = LastGoodSceneState::default();
        state.record_successful_paint(&scene_with_rect(), 800, 540, Instant::now());
        let mut failed_scene = scene_with_rect();

        let result =
            state.finish_failed_paint(PaintResult::FailedRecoverable, &mut failed_scene, 1024, 700);

        assert_eq!(result, PaintResult::FailedRecoverable);
        assert_eq!(state.consecutive_paint_failures, 1);
        assert_eq!(failed_scene.encoding().n_paths, 0);
    }

    #[test]
    fn unhealthy_failure_does_not_preserve_last_good_scene() {
        let mut state = LastGoodSceneState::default();
        state.record_successful_paint(&scene_with_rect(), 800, 540, Instant::now());
        let mut failed_scene = scene_with_rect();

        let result =
            state.finish_failed_paint(PaintResult::FailedUnhealthy, &mut failed_scene, 800, 540);

        assert_eq!(result, PaintResult::FailedUnhealthy);
        assert_eq!(state.consecutive_paint_failures, 1);
        assert_eq!(failed_scene.encoding().n_paths, 0);
    }

    #[test]
    fn open_new_tab_appends_and_activates() {
        let mut app = AuroraApp::new(test_input());
        assert_eq!(app.tabs.len(), 1);

        app.open_new_tab();

        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active, 1);
        // The new tab shows the built-in new-tab page, not the first tab's DOM.
        assert!(app.input().base_url.is_none());
        // ...with the address bar focused and empty, ready for typing.
        assert_eq!(app.url_edit.as_deref(), Some(""));
    }

    #[test]
    fn switching_tabs_drops_an_in_progress_url_edit() {
        let mut app = AuroraApp::new(test_input());
        app.open_new_tab();
        app.url_edit = Some("example.co".to_string());

        app.activate_tab(0);

        assert!(app.url_edit.is_none());
    }

    #[test]
    fn close_tab_left_of_active_keeps_active_page() {
        let mut app = AuroraApp::new(test_input());
        app.open_new_tab();
        app.open_new_tab();
        assert_eq!(app.active, 2);

        assert!(app.close_tab(0));

        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active, 1, "active index shifts down with the removal");
    }

    #[test]
    fn close_active_tab_falls_through_to_right_neighbour_or_last() {
        let mut app = AuroraApp::new(test_input());
        app.open_new_tab();
        app.open_new_tab();

        // Close the middle tab while it is active.
        app.activate_tab(1);
        assert!(app.close_tab(1));
        assert_eq!(app.active, 1, "right neighbour takes the slot");

        // Close the last tab while it is active.
        assert!(app.close_tab(1));
        assert_eq!(app.active, 0);
    }

    #[test]
    fn closing_the_only_tab_signals_exit() {
        let mut app = AuroraApp::new(test_input());
        assert!(!app.close_tab(0));
        assert!(app.tabs.is_empty());
    }

    #[test]
    fn cycle_tab_wraps_in_both_directions() {
        let mut app = AuroraApp::new(test_input());
        app.open_new_tab();
        app.open_new_tab();
        app.activate_tab(2);

        app.cycle_tab(false);
        assert_eq!(app.active, 0, "forward cycle wraps to the first tab");
        app.cycle_tab(true);
        assert_eq!(app.active, 2, "backward cycle wraps to the last tab");
    }

    #[test]
    fn recoverable_content_paint_failure_preserves_scene_and_schedules_recovery() {
        let mut app = AuroraApp::new(test_input());
        let scene = scene_with_rect();
        app.tab_mut()
            .frame_cache
            .record_successful_paint(&scene, 800, 540, Instant::now());
        let mut failed_scene = Scene::new();

        let result = app.handle_content_paint_failure(
            PaintResult::FailedRecoverable,
            &mut failed_scene,
            800,
            540,
        );

        assert_eq!(result, PaintResult::PreservedLastGoodFrame);
        assert_eq!(failed_scene.encoding().n_paths, scene.encoding().n_paths);
        assert!(app.input().blitz_snapshot_dirty);
        assert!(app.input().needs_reflow);
        assert_eq!(
            app.input().pending_snapshot_rebuild_reason,
            Some(SnapshotRebuildReason::PaintFailure)
        );
    }

    #[test]
    fn async_navigation_discards_stale_response_and_preserves_document_on_failure() {
        let mut app = AuroraApp::new(test_input());
        let original_url = app.input().base_url.clone();

        // 1. Navigation failure preserves the previous document.
        let (tx_err, rx_err) = std::sync::mpsc::channel();
        app.tab_mut().nav_generation = 1;
        app.tab_mut().pending_navigation = Some(PendingNavigation {
            generation: 1,
            url: "https://broken.test/".to_string(),
            scroll_y: 42.0,
            receiver: rx_err,
        });
        tx_err.send(Err("connection refused".to_string())).unwrap();
        assert!(!app.poll_pending_navigation());
        assert_eq!(app.input().base_url, original_url);
        assert!(app.tab().pending_navigation.is_none());

        // 2. Stale response whose generation lags behind nav_generation is ignored.
        let (tx_stale, rx_stale) = std::sync::mpsc::channel();
        app.tab_mut().nav_generation = 3;
        app.tab_mut().pending_navigation = Some(PendingNavigation {
            generation: 2,
            url: "https://stale.test/".to_string(),
            scroll_y: 10.0,
            receiver: rx_stale,
        });
        tx_stale
            .send(Ok("<html><body>stale</body></html>".to_string()))
            .unwrap();
        assert!(!app.poll_pending_navigation());
        assert_eq!(app.input().base_url, original_url);

        // 3. Matching generation commits on the owning thread and restores scroll_y.
        let (tx_ok, rx_ok) = std::sync::mpsc::channel();
        app.tab_mut().nav_generation = 4;
        app.tab_mut().pending_navigation = Some(PendingNavigation {
            generation: 4,
            url: "https://fresh.test/page".to_string(),
            scroll_y: 120.0,
            receiver: rx_ok,
        });
        tx_ok
            .send(Ok("<html><head><title>Fresh</title></head><body>ok</body></html>".to_string()))
            .unwrap();
        assert!(app.poll_pending_navigation());
        assert_eq!(
            app.input().base_url.as_deref(),
            Some("https://fresh.test/page")
        );
        assert_eq!(app.tab().scroll_y, 120.0);

        // 4. Closing a tab while a background navigation is still in flight drops cleanly.
        app.open_new_tab();
        let (tx_live, rx_live) = std::sync::mpsc::channel();
        app.tab_mut().nav_generation = 1;
        app.tab_mut().pending_navigation = Some(PendingNavigation {
            generation: 1,
            url: "https://slow.test/".to_string(),
            scroll_y: 0.0,
            receiver: rx_live,
        });
        assert!(app.close_tab(1));
        assert!(tx_live.send(Ok("<html></html>".to_string())).is_err());
    }
}
