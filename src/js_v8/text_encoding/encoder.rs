use crate::js_v8::node_create::v8_str;
use crate::js_v8::receiver::in_own_window;

use super::{install_accessor, throw_type_error};

fn encoder_key<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Private> {
    let name = v8_str(scope, "aurora.TextEncoder");
    v8::Private::for_api(scope, Some(name))
}

pub(super) fn install_encoder(scope: &mut v8::PinScope<'_, '_>) {
    let template = v8::FunctionTemplate::new(scope, construct_encoder);
    let name = v8_str(scope, "TextEncoder");
    template.set_class_name(name);
    template.read_only_prototype();
    let proto = template.prototype_template(scope);
    install_accessor(scope, proto, "encoding", encoder_encoding);
    let encode_fn = v8::FunctionTemplate::builder_raw(in_own_window(encoder_encode))
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    proto.set(v8_str(scope, "encode").into(), encode_fn.into());
    let encode_into_fn = v8::FunctionTemplate::builder_raw(in_own_window(encoder_encode_into))
        .length(2)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    proto.set(v8_str(scope, "encodeInto").into(), encode_into_fn.into());
    proto.set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );

    let ctor = template
        .get_function(scope)
        .expect("TextEncoder constructor");
    scope
        .get_current_context()
        .global(scope)
        .define_own_property(
            scope,
            name.into(),
            ctor.into(),
            v8::PropertyAttribute::DONT_ENUM,
        );
}

fn construct_encoder(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if !args.is_construct_call() {
        throw_type_error(
            scope,
            "Failed to construct 'TextEncoder': Please use the 'new' operator.",
        );
        return;
    }
    let this = args.this();
    let key = encoder_key(scope);
    let flag = v8::Boolean::new(scope, true);
    this.set_private(scope, key, flag.into());
    rv.set(this.into());
}

fn require_encoder(scope: &mut v8::PinScope<'_, '_>, this: v8::Local<v8::Object>) -> bool {
    let key = encoder_key(scope);
    let ok = this
        .get_private(scope, key)
        .is_some_and(|v| v.boolean_value(scope));
    if !ok {
        throw_type_error(scope, "Illegal invocation");
    }
    ok
}

fn encoder_encoding(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if !require_encoder(scope, args.this()) {
        return;
    }
    rv.set(v8_str(scope, "utf-8").into());
}

fn encoder_encode(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if !require_encoder(scope, args.this()) {
        return;
    }
    let text = if args.get(0).is_undefined() {
        String::new()
    } else {
        let Some(s) = args.get(0).to_string(scope) else {
            return;
        };
        s.to_rust_string_lossy(scope)
    };
    let bytes = text.as_bytes();
    let ab = v8::ArrayBuffer::new(scope, bytes.len());
    if !bytes.is_empty()
        && let Some(ptr) = ab.data()
    {
        // SAFETY: `ab` was just created with exact capacity `bytes.len()`.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.as_ptr().cast::<u8>(), bytes.len())
        };
    }
    if let Some(arr) = v8::Uint8Array::new(scope, ab, 0, bytes.len()) {
        rv.set(arr.into());
    }
}

fn encoder_encode_into(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if !require_encoder(scope, args.this()) {
        return;
    }
    if args.length() < 2 {
        throw_type_error(scope, "TextEncoder.encodeInto: 2 arguments required.");
        return;
    }
    if args.get(0).is_undefined() {
        encode_into_units(scope, &[], args.get(1), &mut rv);
        return;
    }
    let Some(s) = args.get(0).to_string(scope) else {
        return;
    };
    let mut units = vec![0u16; s.length()];
    if !units.is_empty() {
        s.write_v2(scope, 0, &mut units, v8::WriteFlags::empty());
    }
    encode_into_units(scope, &units, args.get(1), &mut rv);
}

fn encode_into_units(
    scope: &mut v8::PinScope<'_, '_>,
    units: &[u16],
    dest_val: v8::Local<v8::Value>,
    rv: &mut v8::ReturnValue,
) {
    let Ok(dest) = v8::Local::<v8::Uint8Array>::try_from(dest_val) else {
        throw_type_error(
            scope,
            "TextEncoder.encodeInto: destination must be a Uint8Array.",
        );
        return;
    };
    let cap = dest.byte_length();
    let detached = dest.has_buffer() && dest.buffer(scope).is_some_and(|b| b.was_detached());
    let dst = if cap > 0 && !detached && !dest.data().is_null() {
        // SAFETY: `dest` is an attached Uint8Array whose backing store has at least `cap` bytes.
        unsafe { std::slice::from_raw_parts_mut(dest.data().cast::<u8>(), cap) }
    } else {
        &mut []
    };

    let mut read = 0usize;
    let mut written = 0usize;
    let mut tmp = [0u8; 4];
    for decoded in char::decode_utf16(units.iter().copied()) {
        let (ch, utf16_len) = match decoded {
            Ok(ch) => (ch, ch.len_utf16()),
            Err(_) => ('\u{FFFD}', 1),
        };
        let encoded = ch.encode_utf8(&mut tmp);
        if written + encoded.len() > dst.len() {
            break;
        }
        dst[written..written + encoded.len()].copy_from_slice(encoded.as_bytes());
        written += encoded.len();
        read += utf16_len;
    }

    let result = v8::Object::new(scope);
    result.set(
        scope,
        v8_str(scope, "read").into(),
        v8::Number::new(scope, read as f64).into(),
    );
    result.set(
        scope,
        v8_str(scope, "written").into(),
        v8::Number::new(scope, written as f64).into(),
    );
    rv.set(result.into());
}
