#![allow(dead_code, unused_imports)]

mod cli;
pub(crate) mod event_loop;
mod fixtures;
pub(crate) mod pipeline;
pub(crate) mod scripts;

pub(crate) use cli::CliOptions;
pub(crate) use pipeline::{fetch_script, run_browser};
