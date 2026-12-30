//! The browser's own interface, drawn by the same engine as pages.

mod dioxus_chrome;
mod display;

pub(in crate::window) use dioxus_chrome::{
    ChromeHit, ChromeProps, ChromeRenderer, Pinning, TabLabel,
};
