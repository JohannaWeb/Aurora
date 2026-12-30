mod address_bar;
mod clicks;
mod keyboard;
mod navigation;
mod pointer;
#[cfg(test)]
mod tests;
mod window_frame;

pub(super) use clicks::Clicks;

use super::app::AuroraApp;
use std::sync::Arc;
use vello::wgpu::PresentMode;
use winit::event::{ElementState, StartCause, WindowEvent};
use winit::event_loop::ControlFlow;
use winit::window::Window;

impl winit::application::ApplicationHandler for AuroraApp {
    fn new_events(&mut self, event_loop: &winit::event_loop::ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            self.request_redraw();
        }
        self.schedule_next_frame(event_loop);
    }

    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        let viewport = *self.input().viewport.borrow();
        let initial_width = viewport.width.max(1.0) as u32;
        let initial_height = viewport.height.max(1.0) as u32;
        let window_attr = Window::default_attributes()
            .with_title("Aurora")
            .with_decorations(false)
            .with_min_inner_size(winit::dpi::LogicalSize::new(520.0, 360.0))
            .with_inner_size(winit::dpi::LogicalSize::new(
                viewport.width as f64,
                viewport.height as f64,
            ));

        let window = Arc::new(
            event_loop
                .create_window(window_attr)
                .expect("failed to create window"),
        );
        self.window = Some(window.clone());

        let surface = pollster::block_on(self.context.create_surface(
            window.clone(),
            initial_width,
            initial_height,
            PresentMode::Fifo,
        ))
        .expect("failed to create surface");
        self.surface = Some(surface);
        self.renderers
            .resize_with(self.context.devices.len(), || None);
        window.request_redraw();
        self.schedule_next_frame(event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => self.handle_resize(size.width, size.height),
            WindowEvent::Moved(_) => {
                self.place_glass();
                self.request_redraw();
            }
            WindowEvent::Focused(focused) => {
                // The next frame passes it to the page.
                self.window_focused = focused;
                self.request_redraw();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_x = position.x;
                self.mouse_y = position.y;
                self.update_hover_and_cursor();
            }
            WindowEvent::CursorLeft { .. } => {
                self.move_page_pointer(None);
                self.clear_page_hover();
                if self.chrome.point_at(None) {
                    self.request_redraw();
                }
                self.set_cursor_icon(winit::window::CursorIcon::Default);
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: winit::event::MouseButton::Left,
                ..
            } => self.handle_mouse_press(event_loop),
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: winit::event::MouseButton::Left,
                ..
            } => self.handle_mouse_release(),
            WindowEvent::RedrawRequested => {
                if self.surface.is_some() {
                    let _ = self.run_frame_tasks();
                    self.render();
                    self.schedule_next_frame(event_loop);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => self.handle_keyboard(event_loop, event),
            WindowEvent::MouseWheel { delta, .. } => {
                let scroll_amount = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, dy) => dy * 30.0,
                    winit::event::MouseScrollDelta::PixelDelta(pos) => pos.y as f32,
                };
                if self.is_over_page() {
                    self.scroll_by(-scroll_amount);
                } else if self.chrome.scroll_tabs(f64::from(-scroll_amount)) {
                    self.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        // Timers and network callbacks can navigate too (location, forms).
        self.follow_pending_navigation();
        let runtime_dirty = self
            .input()
            .runtime
            .as_ref()
            .map(|r| r.has_dirty_bits())
            .unwrap_or(false);
        let blitz_delivered = self
            .input()
            .blitz_doc
            .as_ref()
            .is_some_and(|doc| doc.borrow().has_delivered_resources());
        if (self.timer_is_due()
            || self.has_active_media()
            || self.input().needs_reflow
            || runtime_dirty
            || blitz_delivered)
            && self.run_frame_tasks()
        {
            self.request_redraw();
        }
        self.schedule_next_frame(event_loop);
    }
}

impl AuroraApp {
    fn handle_resize(&mut self, width: u32, height: u32) {
        if let Some(surface) = self.surface.as_mut() {
            self.context.resize_surface(surface, width, height);
        }
        self.place_glass();
        self.reflow(width, height);
        self.request_redraw();
    }

    fn scroll_by(&mut self, amount: f32) {
        let content_height = self.page_size().height;
        let doc_height = self
            .input()
            .blitz_doc
            .as_ref()
            .map(|doc| doc.borrow().document_height())
            .unwrap_or_default();
        let max_scroll = (doc_height - content_height).max(0.0);
        let tab = self.tab_mut();
        tab.scroll_y = (tab.scroll_y + amount as f64).clamp(0.0, max_scroll as f64);
        self.sync_blitz_scroll();
        self.request_redraw();
    }

    pub(super) fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn timer_is_due(&self) -> bool {
        self.next_runtime_deadline()
            .map(|deadline| deadline <= crate::clock::now())
            .unwrap_or(false)
    }

    fn schedule_next_frame(&self, event_loop: &winit::event_loop::ActiveEventLoop) {
        let media_deadline = self
            .has_active_media()
            .then(|| crate::clock::now() + std::time::Duration::from_millis(8));
        let now = crate::clock::now();
        let chrome_deadline = self.tab().chrome_deadline(now);
        let picture_deadline = self.picture_deadline(now);
        let next_deadline = [
            self.next_runtime_deadline(),
            media_deadline,
            chrome_deadline,
            picture_deadline,
        ]
        .into_iter()
        .flatten()
        .min();
        if let Some(deadline) = next_deadline {
            event_loop.set_control_flow(ControlFlow::WaitUntil(crate::clock::to_real(deadline)));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn has_active_media(&self) -> bool {
        self.input()
            .runtime
            .as_ref()
            .is_some_and(|r| r.has_active_media())
    }
}
