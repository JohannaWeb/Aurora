//! V8 engine backend (via the `v8` crate, denoland/rusty_v8 bindings).
//!
//! Executes real JavaScript in a V8 isolate behind the `JsRuntime` trait used by
//! the runner.

mod animation_events;
mod attr_nodes;
mod bindings;
#[cfg(test)]
mod bindings_tests;
mod capture;
mod collections;
mod create_event;
mod crypto;
mod css_namespace;
mod css_rules;
#[cfg(test)]
mod css_tests;
mod custom_elements;
mod determinism;
mod dom_exception;
mod dom_impl;
mod dom_implementation;
mod editing;
mod event_handlers;
mod event_init;
mod form_associated;
mod function_shape;
mod function_source;
mod history;
mod html_all_collection;
mod image_decode;
mod image_load;
mod inline_handlers;
mod internals;
mod link_load;
mod location;
mod media_element;
mod media_source;
mod mutation_observer;
mod navigator;
mod node_create;
mod performance;
mod receiver;
mod registry;
mod runtime;
#[cfg(test)]
mod runtime_tests;
mod screen;
mod script_load;
mod selectors;
pub(crate) mod storage;
mod streams;
mod style_class;
mod subtle_crypto;
#[cfg(test)]
mod teardown_tests;
mod templates;
#[cfg(test)]
mod tests_mirror_equivalence;
mod text_encoding;
mod tree;
mod v8_ext;
mod web_url;
mod window_browser;
mod window_event;
mod window_members;
mod window_name;
mod window_tree;

pub(crate) use runtime::V8Runtime;
