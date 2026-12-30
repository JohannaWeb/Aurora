//! Window and screenshot rendering.

mod app;
mod app_handler;
mod chrome;
mod glass;
mod input;
mod insets;
mod open;
mod screenshot;
mod session_history;
mod wallpaper;

pub use input::WindowInput;
pub(crate) use insets::Insets;
pub use open::open;
