//! WebIDL §3.2 conversions from JS values.
#![allow(dead_code)] // Each conversion is used once an IDL member needs it.

use super::{Error, Fallible, NodeOrString, NodePtr, NodeRegistry, unwrap_node};

pub(in crate::js_v8) fn string(
    scope: &mut v8::PinScope<'_, '_>,
    v: v8::Local<v8::Value>,
) -> Fallible<String> {
    Ok(v.to_string(scope)
        .ok_or(Error::Pending)?
        .to_rust_string_lossy(scope))
}

/// ConvertToInt without [EnforceRange]/[Clamp]: truncate, then wrap
/// modulo 2^bits into the type's range.
pub(super) fn integer(
    scope: &mut v8::PinScope<'_, '_>,
    v: v8::Local<v8::Value>,
    bits: u32,
    signed: bool,
) -> Fallible<f64> {
    Ok(wrap_integer(
        v.number_value(scope).ok_or(Error::Pending)?,
        bits,
        signed,
    ))
}

pub(super) fn wrap_integer(x: f64, bits: u32, signed: bool) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return 0.0;
    }
    let modulus = 2f64.powi(bits as i32);
    let x = x.trunc().rem_euclid(modulus);
    if signed && x >= modulus / 2.0 {
        x - modulus
    } else {
        x
    }
}

pub(super) fn float(
    scope: &mut v8::PinScope<'_, '_>,
    v: v8::Local<v8::Value>,
    double: bool,
    unrestricted: bool,
) -> Fallible<f64> {
    let x = v.number_value(scope).ok_or(Error::Pending)?;
    let x = if double { x } else { x as f32 as f64 };
    if !unrestricted && !x.is_finite() {
        return Err(Error::Type("The provided value is non-finite.".into()));
    }
    Ok(x)
}

pub(super) fn interface(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    v: v8::Local<v8::Value>,
    interface: &str,
) -> Fallible<NodePtr> {
    unwrap_node(scope, registry, v, interface)
        .ok_or_else(|| Error::Type(format!("parameter is not of type '{interface}'.")))
}

/// A Node stays a node; anything else converts to a string.
pub(super) fn node_or_string(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &NodeRegistry,
    v: v8::Local<v8::Value>,
) -> Fallible<NodeOrString> {
    match unwrap_node(scope, registry, v, "Node") {
        Some(node) => Ok(NodeOrString::Node(node)),
        None => string(scope, v).map(NodeOrString::String),
    }
}

#[cfg(test)]
mod tests {
    use super::wrap_integer;

    #[test]
    fn integer_conversion_wraps_like_webidl() {
        let cases = [
            (1.9, 32, true, 1.0),
            (-1.9, 32, true, -1.0),
            (f64::NAN, 32, true, 0.0),
            (f64::INFINITY, 16, false, 0.0),
            (-1.0, 16, false, 65535.0),
            (65536.0 + 5.0, 16, false, 5.0),
            (2147483648.0, 32, true, -2147483648.0),
            (4294967295.0, 32, true, -1.0),
            (-129.0, 8, true, 127.0),
            (300.0, 8, false, 44.0),
        ];
        for (input, bits, signed, expected) in cases {
            assert_eq!(
                wrap_integer(input, bits, signed),
                expected,
                "{input} as {bits}/{signed}"
            );
        }
    }
}
