//! Media Source Extensions (W3C MSE): `MediaSource`, `SourceBuffer`,
//! `SourceBufferList`, `TimeRanges`, and the `URL.createObjectURL` /
//! `URL.revokeObjectURL` object registry.
//!
//! Every JS `SourceBuffer` delegates directly to a native Rust
//! [`crate::media::source_buffer_processor::SourceBufferProcessor`] hosted on
//! the attached media element's [`crate::media::mse::MseMediaPlayer`]. Byte
//! stream validation, elementary demuxing, Coded Frame Processing, Coded Frame
//! Removal, Coded Frame Eviction, and `buffered` range computation are all
//! driven by the single spec-compliant Rust pipeline.

mod clock;
mod controls;
mod mime;
mod source_buffer_cb;

use crate::js_v8::node_create::v8_str;

pub(super) use clock::{advance_players, has_active_players, has_pending_decodes};

const BOOTSTRAP_JS: &str = concat!(
    "(function() {\n",
    include_str!("js_ranges_tracks.js"),
    "\n",
    include_str!("js_source_buffer.js"),
    "\n",
    include_str!("js_media_source.js"),
    "\n})();\n",
);

/// Install `TimeRanges`, `SourceBufferList`, `SourceBuffer`, `MediaSource`,
/// and the `URL.createObjectURL` / `URL.revokeObjectURL` object registry.
///
/// Must run after `v8_base.js` and `event_constructors.js` (so `EventTarget`,
/// `Event`, `DOMException`, and `URL` exist) and before `v8_post.js` (so
/// media elements and `navigator.mediaCapabilities` can bind to MSE).
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    macro_rules! bind_fn {
        ($name:literal, $cb:path) => {
            if let Some(f) = v8::Function::new(scope, $cb) {
                let k = v8_str(scope, $name);
                global.set(scope, k.into(), f.into());
            }
        };
    }
    bind_fn!(
        "__aurora_mse_is_type_supported__",
        source_buffer_cb::mse_is_type_supported_cb
    );
    bind_fn!("__aurora_mse_sb_add__", source_buffer_cb::sb_add_cb);
    bind_fn!("__aurora_mse_sb_remove__", source_buffer_cb::sb_remove_cb);
    bind_fn!(
        "__aurora_mse_sb_prepare_append__",
        source_buffer_cb::sb_prepare_append_cb
    );
    bind_fn!("__aurora_mse_sb_append__", source_buffer_cb::sb_append_cb);
    bind_fn!(
        "__aurora_mse_sb_buffered__",
        source_buffer_cb::sb_buffered_cb
    );
    bind_fn!(
        "__aurora_mse_sb_remove_range__",
        controls::sb_remove_range_cb
    );
    bind_fn!("__aurora_mse_sb_abort__", controls::sb_abort_cb);
    bind_fn!("__aurora_mse_sb_change_type__", controls::sb_change_type_cb);
    bind_fn!("__aurora_mse_sb_set_prop__", controls::sb_set_prop_cb);
    bind_fn!(
        "__aurora_mse_highest_buffered__",
        controls::mse_highest_buffered_cb
    );
    bind_fn!("__aurora_media_control__", controls::media_control_cb);
    bind_fn!("__aurora_media_quality__", controls::media_quality_cb);
    bind_fn!(
        "__aurora_fullscreen_change__",
        controls::fullscreen_change_cb
    );

    v8::tc_scope!(let scope, scope);
    if let Some(code) = v8::String::new(scope, BOOTSTRAP_JS)
        && let Some(script) = v8::Script::compile(scope, code, None)
        && script.run(scope).is_none()
    {
        let msg = scope
            .exception()
            .and_then(|e| e.to_string(scope))
            .map(|s| s.to_rust_string_lossy(scope))
            .unwrap_or_else(|| "unknown error".into());
        log::warn!(target: "aurora::js", "[JS] media_source bootstrap failed: {msg}");
    }
}
