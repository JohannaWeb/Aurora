//! Lets other threads wake the window's event loop, which sleeps until the next
//! thing it knows of is due.

use std::sync::{Mutex, OnceLock, PoisonError};

use winit::event_loop::EventLoopProxy;

static WINDOW: OnceLock<Mutex<EventLoopProxy<()>>> = OnceLock::new();

/// Has [`window`] wake this event loop from now on.
pub(crate) fn set_window(proxy: EventLoopProxy<()>) {
    let _ = WINDOW.set(Mutex::new(proxy));
}

/// Has the window look for work, from any thread. Without a window nothing
/// sleeps for long.
pub(crate) fn window() {
    if let Some(proxy) = WINDOW.get() {
        let proxy = proxy.lock().unwrap_or_else(PoisonError::into_inner);
        // It fails when the window is closed already.
        let _ = proxy.send_event(());
    }
}
