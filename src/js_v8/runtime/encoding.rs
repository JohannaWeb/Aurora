use super::v8_str;

pub(super) fn atob(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(str_val) = args.get(0).to_string(scope) else {
        return;
    };
    let s = str_val.to_rust_string_lossy(scope);
    let Some(decoded) = base64_decode_bytes(&s) else {
        super::super::dom_exception::throw_dom_exception(
            scope,
            "InvalidCharacterError",
            "Failed to execute 'atob': The string to be decoded is not correctly encoded.",
        );
        return;
    };
    if let Some(js_str) = v8::String::new_from_one_byte(scope, &decoded, v8::NewStringType::Normal)
    {
        retval.set(js_str.into());
    }
}

pub(super) fn btoa(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(str_val) = args.get(0).to_string(scope) else {
        return;
    };
    let s = str_val.to_rust_string_lossy(scope);
    let mut raw = Vec::with_capacity(s.len());
    for ch in s.chars() {
        let code = ch as u32;
        if code > 0xFF {
            super::super::dom_exception::throw_dom_exception(
                scope,
                "InvalidCharacterError",
                "Failed to execute 'btoa': The string to be encoded contains characters outside of the Latin1 range.",
            );
            return;
        }
        raw.push(code as u8);
    }
    let encoded = base64_encode(&raw);
    retval.set(v8_str(scope, &encoded).into());
}

// write_header, read_header.
use v8::{ValueDeserializerHelper as _, ValueSerializerHelper as _};

pub(super) fn structured_clone(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    // <https://html.spec.whatwg.org/multipage/structured-data.html#dom-structuredclone>:
    // StructuredSerialize then StructuredDeserialize, which V8's
    // ValueSerializer implements. Functions, symbols and platform objects
    // (wrappers have internal fields, so they are host objects) throw
    // DataCloneError. The `transfer` option is not supported.
    let Some(data) = structured_serialize(scope, args.get(0)) else {
        return;
    };
    if let Some(clone) = structured_deserialize(scope, &data) {
        retval.set(clone);
    }
}

/// <https://html.spec.whatwg.org/multipage/structured-data.html#structuredserialize>;
/// `None` with a `DataCloneError` pending.
pub(in crate::js_v8) fn structured_serialize(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<v8::Value>,
) -> Option<Vec<u8>> {
    serialize_with_buffers(scope, value, &[])
}

pub(super) fn serialize_with_buffers(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<v8::Value>,
    buffers: &[v8::Local<v8::ArrayBuffer>],
) -> Option<Vec<u8>> {
    let context = scope.get_current_context();
    let serializer = v8::ValueSerializer::new(scope, Box::new(StructuredClone));
    for (index, buffer) in buffers.iter().enumerate() {
        serializer.transfer_array_buffer(index as u32, *buffer);
    }
    serializer.write_header();
    (serializer.write_value(context, value) == Some(true)).then(|| serializer.release())
}

/// <https://html.spec.whatwg.org/multipage/structured-data.html#structureddeserialize>
/// of what [`structured_serialize`] produced.
pub(in crate::js_v8) fn structured_deserialize<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    data: &[u8],
) -> Option<v8::Local<'s, v8::Value>> {
    deserialize_with_buffers(scope, data, &[])
}

pub(super) fn deserialize_with_buffers<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    data: &[u8],
    buffers: &[v8::SharedRef<v8::BackingStore>],
) -> Option<v8::Local<'s, v8::Value>> {
    let context = scope.get_current_context();
    let deserializer = v8::ValueDeserializer::new(scope, Box::new(StructuredClone), data);
    if deserializer.read_header(context) != Some(true) {
        return None;
    }
    for (index, backing_store) in buffers.iter().enumerate() {
        let buffer = v8::ArrayBuffer::with_backing_store(scope, backing_store);
        deserializer.transfer_array_buffer(index as u32, buffer);
    }
    deserializer.read_value(context)
}

struct StructuredClone;

impl v8::ValueSerializerImpl for StructuredClone {
    fn throw_data_clone_error<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        message: v8::Local<'s, v8::String>,
    ) {
        let message = message.to_rust_string_lossy(scope);
        super::super::dom_exception::throw_dom_exception(scope, "DataCloneError", &message);
    }

    /// Platform objects without serialization steps (nodes, events, ...).
    fn write_host_object<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        _object: v8::Local<'s, v8::Object>,
        _serializer: &dyn v8::ValueSerializerHelper,
    ) -> Option<bool> {
        super::super::dom_exception::throw_dom_exception(
            scope,
            "DataCloneError",
            "This object could not be cloned.",
        );
        None
    }
}

impl v8::ValueDeserializerImpl for StructuredClone {}

// Base64 utilities shared with the JS environment.
fn base64_encode(input: &[u8]) -> String {
    const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(CHARS[((n >> 18) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 12) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 6) & 0x3f) as usize] as char);
        out.push(CHARS[(n & 0x3f) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(CHARS[((n >> 18) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 12) & 0x3f) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(CHARS[((n >> 18) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 12) & 0x3f) as usize] as char);
        out.push(CHARS[((n >> 6) & 0x3f) as usize] as char);
        out.push('=');
    }
    out
}

/// WHATWG Infra forgiving-base64 decode returning raw Latin-1 bytes (`0x00..=0xFF`).
/// <https://infra.spec.whatwg.org/#forgiving-base64-decode>
fn base64_decode_bytes(input: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut bytes: Vec<u8> = Vec::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\t' | '\n' | '\x0c' | '\r' | ' ') {
            continue;
        }
        let code = ch as u32;
        if code > 0x7F {
            return None;
        }
        bytes.push(code as u8);
    }
    if bytes.len() % 4 == 0 {
        if bytes.ends_with(b"==") {
            bytes.truncate(bytes.len() - 2);
        } else if bytes.ends_with(b"=") {
            bytes.truncate(bytes.len() - 1);
        }
    }
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let (chunks, remainder) = bytes.as_chunks::<4>();
    for chunk in chunks {
        let a = val(chunk[0])? as u32;
        let b = val(chunk[1])? as u32;
        let c = val(chunk[2])? as u32;
        let d = val(chunk[3])? as u32;
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
    }
    match remainder {
        [] => {}
        [c0, c1] => {
            let a = val(*c0)? as u32;
            let b = val(*c1)? as u32;
            let n = (a << 18) | (b << 12);
            out.push(((n >> 16) & 0xff) as u8);
        }
        [c0, c1, c2] => {
            let a = val(*c0)? as u32;
            let b = val(*c1)? as u32;
            let c = val(*c2)? as u32;
            let n = (a << 18) | (b << 12) | (c << 6);
            out.push(((n >> 16) & 0xff) as u8);
            out.push(((n >> 8) & 0xff) as u8);
        }
        _ => return None,
    }
    Some(out)
}
