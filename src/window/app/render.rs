use std::time::{Duration, Instant};
use vello::kurbo::{Affine, Rect, RoundedRect};
use vello::peniko::{Color, Fill};
use vello::{Renderer, RendererOptions, Scene, wgpu};

use super::{AuroraApp, Tab};
use crate::blitz_document::PaintResult;
use crate::media::gpu_yuv::GpuVideoCompositor;
use crate::render::{SnapshotRebuildReason, ViewportSize};
use crate::window::chrome::{ChromeProps, Pinning, TabLabel};

/// How round the corners of the page are.
pub(in crate::window) const PAGE_RADIUS: f64 = 10.0;

impl AuroraApp {
    pub(in crate::window) fn render(&mut self) {
        // Extract what we need from surface before any mutable borrows of self.
        let (width, height, dev_id) = {
            let Some(s) = self.surface.as_ref() else {
                return; // nothing to render before the surface is configured
            };
            (s.config.width, s.config.height, s.dev_id)
        };

        let mut scene = Scene::new();
        if !self.fullscreen {
            if self.glass.poll() {
                self.place_glass();
            }
            let window = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
            self.glass.paint(&mut scene, &window);
            let props = self.chrome_props();
            let identity = self.input().identity.clone();
            let insets = self.insets();
            self.chrome.show(props, insets, (width, height), &identity);
            self.chrome.paint_behind_page(&mut scene);
        }
        paint_content_layer(self, &mut scene, width, height);
        if !self.fullscreen {
            self.chrome.paint_over_page(&mut scene, &self.glass);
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

    /// Lines the wallpaper up with the desktop's. Wayland doesn't tell where a
    /// window is; the wallpaper fills the window then.
    pub(in crate::window) fn place_glass(&mut self) {
        let Some(window) = &self.window else { return };
        let rect = |x: i32, y: i32, size: winit::dpi::PhysicalSize<u32>| {
            let origin = (f64::from(x), f64::from(y));
            let size = (f64::from(size.width), f64::from(size.height));
            Rect::from_origin_size(origin, size)
        };
        let size = window.inner_size();
        let position = window.inner_position().ok();
        let (window, screen) = match (position, window.current_monitor()) {
            (Some(at), Some(screen)) => {
                let origin = screen.position();
                (
                    rect(at.x, at.y, size),
                    rect(origin.x, origin.y, screen.size()),
                )
            }
            _ => (rect(0, 0, size), rect(0, 0, size)),
        };
        self.glass.put(window, screen);
    }

    /// Chrome props for the live window: every tab's label plus the active
    /// tab's URL, telemetry, and identity. Refreshes DOM-walked labels and
    /// node counters only for tabs marked `chrome_dirty`, and not every frame.
    fn chrome_props(&mut self) -> ChromeProps {
        let now = crate::clock::now();
        for index in 0..self.tabs.len() {
            let tab = &mut self.tabs[index];
            if tab
                .chrome_deadline(now)
                .is_some_and(|deadline| deadline <= now)
            {
                tab.chrome_refreshed = Some(now);
                let url = tab.input.display_url();
                tab.chrome_label = TabLabel::new(&url, &tab.input.dom);
                tab.chrome_diagnostics = ChromeProps::diagnostics_for_dom(&tab.input.dom);
                (tab.icon).update(&url, &tab.input.dom, &tab.input.identity);
                tab.chrome_dirty = false;
            }
            if tab.icon.poll() {
                self.keep_essential_icon(index);
            }
        }
        let label = |tab: &Tab| {
            let pinning = if tab.essential.is_some() {
                Pinning::Pinned
            } else if (self.essentials.address_for(&tab.input.display_url())).is_some() {
                Pinning::Possible
            } else {
                Pinning::Impossible
            };
            let label = tab.chrome_label.clone().with_icon(tab.icon.image());
            label.with_pinning(pinning)
        };
        let labels = self.tabs.iter().map(label).collect();
        let active_tab = &self.tabs[self.active];
        let url = active_tab.input.display_url();
        let mut props = ChromeProps::new(
            &url,
            active_tab.chrome_diagnostics.clone(),
            &active_tab.input.identity,
            labels,
            self.active,
        );
        props.url_edit = self.url_edit.clone();
        (props.essentials, props.active_essential) = self.essential_labels();
        props.focused = self.window_focused;
        props.glass = self.glass.is_there();
        props.new_tab = active_tab.input.is_new_tab();
        (props.can_go_back, props.can_go_forward) = active_tab.can_traverse();
        props
    }

    pub(super) fn handle_content_paint_failure(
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
pub(super) struct LastGoodSceneState {
    pub(super) last_good_scene: Option<Scene>,
    pub(super) last_good_scene_size: Option<(u32, u32)>,
    pub(super) last_successful_paint_time: Option<Instant>,
    pub(super) consecutive_paint_failures: u32,
}

impl LastGoodSceneState {
    pub(super) fn record_successful_paint(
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

    pub(super) fn finish_failed_paint(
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
    let insets = app.insets();
    let page = insets.page_size(ViewportSize {
        width: width as f32,
        height: height as f32,
    });
    let (left, top) = (f64::from(insets.left), f64::from(insets.top));
    let (right, bottom) = (left + f64::from(page.width), top + f64::from(page.height));
    let (width, content_height) = (page.width as u32, page.height as u32);
    let place = Affine::translate((left, top));
    // In fullscreen, pulling the edges a hair outside the window keeps the
    // page off the clip's antialiased boundary, which was shaving its left edge.
    let clip = match app.fullscreen {
        true => RoundedRect::new(left - 2.0, top - 2.0, right + 2.0, bottom + 2.0, 0.0),
        false => RoundedRect::new(left, top, right, bottom, PAGE_RADIUS),
    };
    let blend = vello::peniko::BlendMode::default();
    scene.push_layer(Fill::NonZero, blend, 1.0, Affine::IDENTITY, &clip);
    if let Some(blitz_doc) = app.input().blitz_doc.as_ref().cloned() {
        let scroll_y = app.tab().scroll_y;
        let doc_ptr = std::rc::Rc::as_ptr(&blitz_doc) as usize;
        let (needs_repaint, layout_gen) = {
            let d = blitz_doc.borrow();
            (d.needs_repaint(), d.layout_generation())
        };
        let cache_key = (
            doc_ptr,
            width,
            content_height,
            scroll_y.to_bits(),
            layout_gen,
        );
        if !needs_repaint
            && app.tab().cached_content_key == Some(cache_key)
            && let Some(cached) = app.tab().cached_content_scene.as_ref()
        {
            scene.append(cached, Some(place));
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
        scene.append(&content_scene, Some(place));
    }
    scene.pop_layer();
}
