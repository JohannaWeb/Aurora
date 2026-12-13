//! Assembled JavaScript polyfill bundles included at compile time.
//!
//! Each multi-file polyfill is concatenated into a single script string with
//! explicit newline separators so closure scope, IIFE boundaries, strict mode,
//! and execution order remain identical to the original monolithic file.

pub(super) const NETWORKING_JS: &str = concat!(
    include_str!("network_js/helpers.js"),
    "\n",
    include_str!("network_js/xhr.js"),
    "\n",
    include_str!("network_js/fetch_response.js"),
);

pub(super) const V8_BASE_JS: &str = concat!(
    include_str!("../../js_polyfills/v8_base/event_target_and_prototypes.js"),
    "\n",
    include_str!("../../js_polyfills/v8_base/observers.js"),
    "\n",
    include_str!("../../js_polyfills/v8_base/viewport_and_compat.js"),
    "\n",
    include_str!("../../js_polyfills/v8_base/url.js"),
    "\n",
    include_str!("../../js_polyfills/v8_base/blob_and_abort.js"),
);

pub(super) const EVENT_CONSTRUCTORS_JS: &str =
    include_str!("../../js_polyfills/event_constructors.js");

pub(super) const TRUSTED_TYPES_JS: &str = include_str!("../../js_polyfills/trusted_types.js");

pub(super) const CUSTOM_ELEMENTS_JS: &str = concat!(
    include_str!("../../js_polyfills/custom_elements/state_and_constructors.js"),
    "\n",
    include_str!("../../js_polyfills/custom_elements/tracing.js"),
    "\n",
    include_str!("../../js_polyfills/custom_elements/template_accessors.js"),
    "\n",
    include_str!("../../js_polyfills/custom_elements/shady_css.js"),
    "\n",
    include_str!("../../js_polyfills/custom_elements/probe.js"),
    "\n",
    include_str!("../../js_polyfills/custom_elements/definitions_and_id_map.js"),
    "\n",
    include_str!("../../js_polyfills/custom_elements/polymer_id_map_hooks.js"),
    "\n",
    include_str!("../../js_polyfills/custom_elements/lifecycle_hooks.js"),
    "\n",
    include_str!("../../js_polyfills/custom_elements/bindings.js"),
    "\n",
    include_str!("../../js_polyfills/custom_elements/upgrade_and_connect.js"),
    "\n",
    include_str!("../../js_polyfills/custom_elements/registry_and_exports.js"),
);

pub(super) const CSS_STUB_JS: &str = include_str!("../../js_polyfills/css_stub.js");

pub(super) const V8_POST_JS: &str = concat!(
    include_str!("../../js_polyfills/v8_post/events_and_tree_walker.js"),
    "\n",
    include_str!("../../js_polyfills/v8_post/input_and_metrics.js"),
    "\n",
    include_str!("../../js_polyfills/v8_post/element_and_canvas.js"),
    "\n",
    include_str!("../../js_polyfills/v8_post/media_element_core.js"),
    "\n",
    include_str!("../../js_polyfills/v8_post/media_element_props.js"),
    "\n",
    include_str!("../../js_polyfills/v8_post/document_and_window.js"),
    "\n",
    include_str!("../../js_polyfills/v8_post/fullscreen.js"),
    "\n",
    include_str!("../../js_polyfills/v8_post/media_session.js"),
    "\n",
    include_str!("../../js_polyfills/v8_post/bootstrap_and_stylesheets.js"),
);
