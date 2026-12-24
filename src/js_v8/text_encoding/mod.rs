//! Native `TextEncoder` and `TextDecoder` (WHATWG Encoding Standard).
//!
//! Replaces the partial UTF-8 JS `TextEncoder` polyfill in `v8_base.js` and
//! adds stateful streaming `TextDecoder` backed by Rust (UTF-8, UTF-16LE,
//! UTF-16BE, and Windows-1252 / Latin-1 labels).

mod decoder;
mod decoder_state;
mod encoder;

use super::node_create::v8_str;
use crate::js_v8::receiver::{Callback, in_own_window};

pub(super) use decoder::buffer_source_bytes;
pub(super) use decoder_state::DecoderState;

/// Install `TextEncoder` and `TextDecoder` constructors on `globalThis`.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    encoder::install_encoder(scope);
    decoder::install_decoder(scope);
}

fn throw_type_error(scope: &mut v8::PinScope<'_, '_>, msg: &str) {
    let msg = v8_str(scope, msg);
    let err = v8::Exception::type_error(scope, msg);
    scope.throw_exception(err);
}

fn throw_range_error(scope: &mut v8::PinScope<'_, '_>, msg: &str) {
    let msg = v8_str(scope, msg);
    let err = v8::Exception::range_error(scope, msg);
    scope.throw_exception(err);
}

fn install_accessor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    proto: v8::Local<'s, v8::ObjectTemplate>,
    name: &str,
    getter_fn: impl Callback,
) {
    let getter = v8::FunctionTemplate::builder_raw(in_own_window(getter_fn))
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    getter.set_class_name(v8_str(scope, &format!("get {name}")));
    getter.remove_prototype();
    proto.set_accessor_property(
        v8_str(scope, name).into(),
        Some(getter),
        None,
        v8::PropertyAttribute::NONE,
    );
}
