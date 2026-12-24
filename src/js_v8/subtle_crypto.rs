//! Native `SubtleCrypto` (`crypto.subtle`) and `CryptoKey` interfaces.
//!
//! <https://w3c.github.io/webcrypto/#subtlecrypto-interface>. `digest()`
//! hashes with SHA-1, SHA-256, SHA-384 or SHA-512 through `ring`. The key
//! operations are not implemented yet: their promises reject with
//! `NotSupportedError`, which is what the spec gives for an algorithm a
//! browser does not support.

use crate::js_v8::receiver::in_own_window;
use std::rc::Rc;

use super::node_create::v8_str;

struct IntrinsicSubtle {
    instance: v8::Global<v8::Object>,
}

/// SubtleCrypto's operations and their WebIDL lengths, `digest` first.
const OPERATIONS: [(&str, i32); 12] = [
    ("digest", 2),
    ("encrypt", 3),
    ("decrypt", 3),
    ("sign", 3),
    ("verify", 4),
    ("generateKey", 3),
    ("deriveKey", 5),
    ("deriveBits", 2),
    ("importKey", 5),
    ("exportKey", 2),
    ("wrapKey", 4),
    ("unwrapKey", 7),
];

/// Installs `SubtleCrypto`, `CryptoKey` and the realm's one SubtleCrypto
/// object, which `crypto.subtle` returns.
pub(super) fn install<'s>(scope: &mut v8::PinScope<'s, '_>, global: v8::Local<'s, v8::Object>) {
    let template = interface(scope, "SubtleCrypto");
    let prototype = template.prototype_template(scope);
    for (index, (name, length)) in OPERATIONS.into_iter().enumerate() {
        let callback: v8::FunctionCallback = if index == 0 {
            in_own_window(digest)
        } else {
            in_own_window(unsupported)
        };
        let operation = v8::FunctionTemplate::builder_raw(callback)
            .data(v8_str(scope, name).into())
            .length(length)
            .constructor_behavior(v8::ConstructorBehavior::Throw)
            .build(scope);
        operation.remove_prototype();
        operation.set_class_name(v8_str(scope, name));
        prototype.set(v8_str(scope, name).into(), operation.into());
    }
    let constructor = expose(scope, global, template, "SubtleCrypto");
    let Some(instance) = template.instance_template(scope).new_instance(scope) else {
        return;
    };
    if let Some(prototype) = constructor.get(scope, v8_str(scope, "prototype").into()) {
        let _ = instance.set_prototype(scope, prototype);
    }
    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicSubtle {
            instance: v8::Global::new(scope, instance),
        }));
    let key = interface(scope, "CryptoKey");
    expose(scope, global, key, "CryptoKey");
}

/// The template of a non-constructible interface called `name`.
fn interface<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
) -> v8::Local<'s, v8::FunctionTemplate> {
    let template = v8::FunctionTemplate::new(scope, illegal_constructor);
    let class_name = v8_str(scope, name);
    template.set_class_name(class_name);
    template.read_only_prototype();
    template.prototype_template(scope).set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        class_name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    template
}

/// Puts the interface object of a finished `template` on `global`.
fn expose<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    template: v8::Local<'s, v8::FunctionTemplate>,
    name: &str,
) -> v8::Local<'s, v8::Function> {
    let constructor = template.get_function(scope).expect("interface object");
    let _ = global.define_own_property(
        scope,
        v8_str(scope, name).into(),
        constructor.into(),
        v8::PropertyAttribute::DONT_ENUM,
    );
    constructor
}

/// The realm's SubtleCrypto object, for `crypto.subtle`.
pub(super) fn subtle<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Object>> {
    let slot = scope.get_current_context().get_slot::<IntrinsicSubtle>()?;
    Some(v8::Local::new(scope, &slot.instance))
}

fn illegal_constructor(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let message = v8_str(scope, "Illegal constructor");
    let error = v8::Exception::type_error(scope, message);
    scope.throw_exception(error);
}

/// A new promise for an operation's result, or None (with the promise
/// already rejected) if `this` is not the SubtleCrypto object.
fn begin<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
    retval: &mut v8::ReturnValue,
) -> Option<v8::Local<'s, v8::PromiseResolver>> {
    let resolver = v8::PromiseResolver::new(scope)?;
    retval.set(resolver.get_promise(scope).into());
    if subtle(scope) != Some(args.this()) {
        let message = v8_str(scope, "Illegal invocation");
        let error = v8::Exception::type_error(scope, message);
        resolver.reject(scope, error);
        return None;
    }
    Some(resolver)
}

fn reject_with(
    scope: &mut v8::PinScope<'_, '_>,
    resolver: v8::Local<v8::PromiseResolver>,
    name: &str,
    message: &str,
) {
    if let Some(exception) = super::dom_exception::create(scope, name, message) {
        resolver.reject(scope, exception);
    }
}

fn unsupported(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(resolver) = begin(scope, &args, &mut retval) else {
        return;
    };
    let operation = args.data().to_rust_string_lossy(scope);
    let message =
        format!("Failed to execute '{operation}' on 'SubtleCrypto': Algorithm: Unrecognized name");
    reject_with(scope, resolver, "NotSupportedError", &message);
}

/// The algorithm name of an `AlgorithmIdentifier`: the string itself or the
/// object's `name`. Err holds the exception getting `name` threw.
fn algorithm_name(
    scope: &mut v8::PinScope<'_, '_>,
    algorithm: v8::Local<v8::Value>,
) -> Result<Option<String>, v8::Global<v8::Value>> {
    if algorithm.is_string() {
        return Ok(Some(algorithm.to_rust_string_lossy(scope)));
    }
    let Some(object) = algorithm.to_object(scope).filter(|_| algorithm.is_object()) else {
        return Ok(None);
    };
    v8::tc_scope!(let tc, scope);
    let key = v8_str(tc, "name");
    match object.get(tc, key.into()) {
        Some(name) if name.is_undefined() => Ok(None),
        Some(name) => Ok(Some(name.to_rust_string_lossy(tc))),
        None => {
            let exception = tc.exception().unwrap_or_else(|| v8::undefined(tc).into());
            Err(v8::Global::new(tc, exception))
        }
    }
}

/// The bytes of a `BufferSource`.
fn buffer_source(value: v8::Local<v8::Value>) -> Option<Vec<u8>> {
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) {
        let mut bytes = vec![0; view.byte_length()];
        view.copy_contents(&mut bytes);
        return Some(bytes);
    }
    let buffer = v8::Local::<v8::ArrayBuffer>::try_from(value).ok()?;
    let length = buffer.byte_length();
    let Some(data) = buffer.data().filter(|_| length > 0) else {
        return Some(Vec::new());
    };
    // SAFETY: `data` points at the buffer's `length` bytes, which stay alive
    // while `buffer` is on the stack and no script runs during the copy.
    Some(unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), length) }.to_vec())
}

/// <https://w3c.github.io/webcrypto/#SubtleCrypto-method-digest>
fn digest(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(resolver) = begin(scope, &args, &mut retval) else {
        return;
    };
    let name = match algorithm_name(scope, args.get(0)) {
        Ok(name) => name,
        Err(exception) => {
            let exception = v8::Local::new(scope, exception);
            resolver.reject(scope, exception);
            return;
        }
    };
    let Some(data) = buffer_source(args.get(1)) else {
        let message = v8_str(
            scope,
            "Failed to execute 'digest' on 'SubtleCrypto': The provided value is not of type '(ArrayBuffer or ArrayBufferView)'.",
        );
        let error = v8::Exception::type_error(scope, message);
        resolver.reject(scope, error);
        return;
    };
    let algorithm = match name.map(|name| name.to_ascii_uppercase()).as_deref() {
        Some("SHA-1") => &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
        Some("SHA-256") => &ring::digest::SHA256,
        Some("SHA-384") => &ring::digest::SHA384,
        Some("SHA-512") => &ring::digest::SHA512,
        Some(_) => {
            let message =
                "Failed to execute 'digest' on 'SubtleCrypto': Algorithm: Unrecognized name";
            reject_with(scope, resolver, "NotSupportedError", message);
            return;
        }
        None => {
            let message = v8_str(
                scope,
                "Failed to execute 'digest' on 'SubtleCrypto': Algorithm: name: Missing or not a string",
            );
            let error = v8::Exception::type_error(scope, message);
            resolver.reject(scope, error);
            return;
        }
    };
    let hash = ring::digest::digest(algorithm, &data);
    let store = v8::ArrayBuffer::new_backing_store_from_vec(hash.as_ref().to_vec()).make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    resolver.resolve(scope, buffer.into());
}
