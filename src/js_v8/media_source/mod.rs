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
mod direct;
pub(super) mod frame_callbacks;
mod mime;
mod source_buffer_cb;

pub(super) use clock::{advance_players, has_active_players, has_pending_decodes};
pub(super) use direct::inserted;
pub(super) use mime::{MediaType, codec_named};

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
    macro_rules! bind_fn {
        ($name:literal, $cb:path) => {
            super::internals::set_fn(scope, $name, $cb);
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
    bind_fn!("__aurora_media_load__", direct::media_load_cb);
    bind_fn!("__aurora_media_buffered__", direct::media_buffered_cb);
    bind_fn!("__aurora_can_play_type__", direct::can_play_type_cb);
    bind_fn!("__aurora_media_control__", controls::media_control_cb);
    bind_fn!("__aurora_media_quality__", controls::media_quality_cb);
    bind_fn!(
        "__aurora_fullscreen_change__",
        controls::fullscreen_change_cb
    );

    v8::tc_scope!(let scope, scope);
    if let Err(msg) = super::internals::run_script(scope, BOOTSTRAP_JS) {
        log::warn!(target: "aurora::js", "[JS] media_source bootstrap failed: {msg}");
    }
}
