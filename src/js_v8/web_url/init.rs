//! What `new URLSearchParams(init)` accepts besides a string, and
//! `new Headers(init)` too.

use super::{Pairs, string, type_error};
use crate::js_v8::node_create::v8_str;

/// Convert to `sequence<sequence<USVString>>` or `record<USVString,
/// USVString>`. `None` with an exception pending if that throws.
///
/// `context` starts the error messages, as in "Failed to construct 'X'".
pub(in crate::js_v8) fn from_object(
    scope: &mut v8::PinScope<'_, '_>,
    init: v8::Local<v8::Object>,
    context: &str,
) -> Option<Pairs> {
    let mut pairs = Pairs::new();
    if let Some(items) = sequence(scope, init, context)? {
        for item in items {
            let pair = match v8::Local::<v8::Object>::try_from(item) {
                Ok(item) => sequence(scope, item, context)?,
                Err(_) => None,
            };
            let Some(pair) = pair else {
                let message =
                    format!("{context}: The provided value cannot be converted to a sequence.");
                type_error(scope, &message);
                return None;
            };
            let &[name, value] = pair.as_slice() else {
                let message =
                    format!("{context}: Sequence initializer must only contain pair elements");
                type_error(scope, &message);
                return None;
            };
            pairs.push((string(scope, name)?, string(scope, value)?));
        }
        return Some(pairs);
    }

    let keys = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ONLY_ENUMERABLE,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let keys = init.get_own_property_names(scope, keys)?;
    for index in 0..keys.length() {
        let key = keys.get_index(scope, index)?;
        // Throws for a symbol.
        let name = string(scope, key)?;
        let value = init.get(scope, key)?;
        let value = string(scope, value)?;
        // Different keys can become the same string.
        match pairs.iter_mut().find(|(known, _)| *known == name) {
            Some(pair) => pair.1 = value,
            None => pairs.push((name, value)),
        }
    }
    Some(pairs)
}

/// What `object` iterates over, or `Some(None)` if it is not iterable.
/// `None` with an exception pending if that throws.
///
/// `context` starts the error messages, as in "Failed to construct 'X'".
pub(in crate::js_v8) fn sequence<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<v8::Object>,
    context: &str,
) -> Option<Option<Vec<v8::Local<'s, v8::Value>>>> {
    let symbol = v8::Symbol::get_iterator(scope);
    let method = object.get(scope, symbol.into())?;
    if method.is_null_or_undefined() {
        return Some(None);
    }
    let not_iterable = |scope: &mut v8::PinScope<'_, '_>| {
        let message = format!("{context}: The object must have a callable @@iterator property.");
        type_error(scope, &message);
    };
    let Ok(method) = v8::Local::<v8::Function>::try_from(method) else {
        not_iterable(scope);
        return None;
    };
    let object = v8::Local::new(scope, object);
    let iterator = method.call(scope, object.into(), &[])?;
    let Ok(iterator) = v8::Local::<v8::Object>::try_from(iterator) else {
        not_iterable(scope);
        return None;
    };
    let [next, done, value] = ["next", "done", "value"].map(|name| v8_str(scope, name));
    let next = iterator.get(scope, next.into())?;
    let Ok(next) = v8::Local::<v8::Function>::try_from(next) else {
        not_iterable(scope);
        return None;
    };
    let mut items = Vec::new();
    loop {
        let result = next.call(scope, iterator.into(), &[])?;
        let Ok(result) = v8::Local::<v8::Object>::try_from(result) else {
            not_iterable(scope);
            return None;
        };
        if result.get(scope, done.into())?.boolean_value(scope) {
            return Some(Some(items));
        }
        items.push(result.get(scope, value.into())?);
    }
}
