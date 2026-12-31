use super::app::AuroraApp;
use super::input::WindowInput;
use super::screenshot::render_to_file;
use winit::event_loop::EventLoop;

pub fn open(input: WindowInput) -> Result<(), String> {
    if let Ok(path) = std::env::var("AURORA_SCREENSHOT") {
        return render_to_file(input, &path);
    }

    // A window is interactive; replayed pages keep running in real time.
    crate::clock::follow_real_time();
    crate::clipboard::use_system();
    let event_loop =
        EventLoop::new().map_err(|error| format!("failed to create event loop: {error}"))?;
    crate::wake::set_window(event_loop.create_proxy());
    let mut app = AuroraApp::with_profile(input);
    event_loop
        .run_app(&mut app)
        .map_err(|error| format!("failed to run event loop: {error}"))
}
