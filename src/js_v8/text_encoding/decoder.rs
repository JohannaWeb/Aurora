use crate::js_v8::receiver::in_own_window;
use std::rc::Rc;

use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;

use super::decoder_state::{DecoderState, EncodingKind};
use super::{install_accessor, throw_range_error, throw_type_error};

fn decoder_id_key<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Private> {
    let name = v8_str(scope, "aurora.TextDecoder.id");
    v8::Private::for_api(scope, Some(name))
}

pub(super) fn install_decoder(scope: &mut v8::PinScope<'_, '_>) {
    let template = v8::FunctionTemplate::new(scope, construct_decoder);
    let name = v8_str(scope, "TextDecoder");
    template.set_class_name(name);
    template.read_only_prototype();
    let proto = template.prototype_template(scope);
    install_accessor(scope, proto, "encoding", decoder_encoding);
    install_accessor(scope, proto, "fatal", decoder_fatal);
    install_accessor(scope, proto, "ignoreBOM", decoder_ignore_bom);
    let decode_fn = v8::FunctionTemplate::builder_raw(in_own_window(decoder_decode))
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    proto.set(v8_str(scope, "decode").into(), decode_fn.into());
    proto.set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );

    let ctor = template
        .get_function(scope)
        .expect("TextDecoder constructor");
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

fn construct_decoder(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if !args.is_construct_call() {
        throw_type_error(
            scope,
            "Failed to construct 'TextDecoder': Please use the 'new' operator.",
        );
        return;
    }
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let label = if args.get(0).is_undefined() {
        "utf-8".to_string()
    } else {
        let Some(s) = args.get(0).to_string(scope) else {
            return;
        };
        s.to_rust_string_lossy(scope)
    };
    let Some(encoding) = EncodingKind::from_label(&label) else {
        throw_range_error(
            scope,
            &format!(
                "Failed to construct 'TextDecoder': The encoding label provided ('{label}') is invalid."
            ),
        );
        return;
    };

    let mut fatal = false;
    let mut ignore_bom = false;
    let opts_val = args.get(1);
    if !opts_val.is_undefined() && !opts_val.is_null() {
        if !opts_val.is_object() {
            throw_type_error(
                scope,
                "Failed to construct 'TextDecoder': parameter 2 is not of type 'TextDecoderOptions'.",
            );
            return;
        }
        let Some(opts) = opts_val.to_object(scope) else {
            return;
        };
        if let Some(v) = opts.get(scope, v8_str(scope, "fatal").into()) {
            fatal = v.boolean_value(scope);
        }
        if let Some(v) = opts.get(scope, v8_str(scope, "ignoreBOM").into()) {
            ignore_bom = v.boolean_value(scope);
        }
    }

    let id = {
        let mut decoders = registry.text_decoders.borrow_mut();
        let id = decoders.len();
        decoders.push(DecoderState::new(encoding, fatal, ignore_bom));
        id
    };
    let this = args.this();
    let key = decoder_id_key(scope);
    let id_val = v8::Integer::new_from_unsigned(scope, id as u32);
    this.set_private(scope, key, id_val.into());
    rv.set(this.into());
}

fn decoder_id(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    this: v8::Local<v8::Object>,
) -> Option<usize> {
    let key = decoder_id_key(scope);
    let idx = this
        .get_private(scope, key)
        .and_then(|v| v.uint32_value(scope))
        .map(|id| id as usize)
        .filter(|&id| id < registry.text_decoders.borrow().len());
    if idx.is_none() {
        throw_type_error(scope, "Illegal invocation");
    }
    idx
}

fn with_decoder<R>(
    scope: &mut v8::PinScope<'_, '_>,
    this: v8::Local<v8::Object>,
    f: impl FnOnce(&Rc<NodeRegistry>, &mut DecoderState) -> R,
) -> Option<R> {
    let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
    let id = decoder_id(scope, &registry, this)?;
    let mut decoders = registry.text_decoders.borrow_mut();
    Some(f(&registry, &mut decoders[id]))
}

fn decoder_encoding(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(name) = with_decoder(scope, args.this(), |_, d| d.encoding.canonical_name()) {
        rv.set(v8_str(scope, name).into());
    }
}

fn decoder_fatal(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(fatal) = with_decoder(scope, args.this(), |_, d| d.fatal) {
        rv.set(v8::Boolean::new(scope, fatal).into());
    }
}

fn decoder_ignore_bom(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(ignore) = with_decoder(scope, args.this(), |_, d| d.ignore_bom) {
        rv.set(v8::Boolean::new(scope, ignore).into());
    }
}

fn extract_input_bytes(
    scope: &mut v8::PinScope<'_, '_>,
    val: v8::Local<v8::Value>,
) -> Result<Vec<u8>, ()> {
    if val.is_undefined() {
        return Ok(Vec::new());
    }
    if let Some(bytes) = buffer_source_bytes(val) {
        return Ok(bytes);
    }
    throw_type_error(
        scope,
        "Failed to execute 'decode' on 'TextDecoder': The provided value is not of type '(ArrayBuffer or ArrayBufferView)'.",
    );
    Err(())
}

/// A copy of the bytes of a `BufferSource` (an `ArrayBufferView`,
/// `ArrayBuffer` or `SharedArrayBuffer`); `None` for any other value.
pub(in crate::js_v8) fn buffer_source_bytes(val: v8::Local<v8::Value>) -> Option<Vec<u8>> {
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(val) {
        let len = view.byte_length();
        let mut bytes = vec![0u8; len];
        if len > 0 {
            let copied = view.copy_contents(&mut bytes);
            bytes.truncate(copied);
        }
        return Some(bytes);
    }
    if let Ok(ab) = v8::Local::<v8::ArrayBuffer>::try_from(val) {
        let len = ab.byte_length();
        if len == 0 || ab.was_detached() {
            return Some(Vec::new());
        }
        let Some(ptr) = ab.data() else {
            return Some(Vec::new());
        };
        let mut bytes = vec![0u8; len];
        // SAFETY: `ab` is live and non-detached with `len` bytes at `ptr`.
        unsafe {
            std::ptr::copy_nonoverlapping(ptr.as_ptr().cast::<u8>(), bytes.as_mut_ptr(), len)
        };
        return Some(bytes);
    }
    if let Ok(sab) = v8::Local::<v8::SharedArrayBuffer>::try_from(val) {
        let len = sab.byte_length();
        let store = sab.get_backing_store();
        let Some(ptr) = store.data() else {
            return Some(Vec::new());
        };
        let mut bytes = vec![0u8; len];
        // SAFETY: `sab` backing store is live with `len` bytes at `ptr`.
        unsafe {
            std::ptr::copy_nonoverlapping(ptr.as_ptr().cast::<u8>(), bytes.as_mut_ptr(), len)
        };
        return Some(bytes);
    }
    None
}

fn decoder_decode(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let Some(registry) = scope.get_current_context().get_slot::<NodeRegistry>() else {
        return;
    };
    let Some(id) = decoder_id(scope, &registry, args.this()) else {
        return;
    };

    let mut stream = false;
    let opts_val = args.get(1);
    if !opts_val.is_undefined() && !opts_val.is_null() {
        if !opts_val.is_object() {
            throw_type_error(
                scope,
                "Failed to execute 'decode' on 'TextDecoder': parameter 2 is not of type 'TextDecodeOptions'.",
            );
            return;
        }
        let Some(opts) = opts_val.to_object(scope) else {
            return;
        };
        if let Some(v) = opts.get(scope, v8_str(scope, "stream").into()) {
            stream = v.boolean_value(scope);
        }
    }

    let Ok(bytes) = extract_input_bytes(scope, args.get(0)) else {
        return;
    };
    let result = registry.text_decoders.borrow_mut()[id].decode(&bytes, stream);
    match result {
        Ok(decoded) => rv.set(v8_str(scope, &decoded).into()),
        Err(msg) => throw_type_error(scope, msg),
    }
}
