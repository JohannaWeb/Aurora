//! `URLSearchParams`: <https://url.spec.whatwg.org/#interface-urlsearchparams>.

use super::init;
use super::iterator::{self, Kind};
use super::{
    Realm, constructor_template, define_global, interface, method, private, require_arguments,
    set_private, set_state, state, string, type_error,
};
use crate::js_v8::bindings;
use crate::js_v8::node_create::v8_str;
use url::form_urlencoded;
use v8::MapFnTo;

/// The private that holds the serialized list.
const QUERY: &str = "URLSearchParams.query";
/// The private that holds the `URL` whose `searchParams` this is.
const URL: &str = "URLSearchParams.url";

pub(super) type Pairs = Vec<(String, String)>;

pub(super) fn install<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Function> {
    let template = constructor_template(scope, "URLSearchParams", 0, construct);
    let prototype = template.prototype_template(scope);
    let size = bindings::function(scope, get_size.map_fn_to(), "get size", 0);
    prototype.set_accessor_property(
        v8_str(scope, "size").into(),
        Some(size),
        None,
        v8::PropertyAttribute::NONE,
    );
    method(scope, &prototype, "append", 2, append);
    method(scope, &prototype, "delete", 1, delete);
    method(scope, &prototype, "get", 1, get);
    method(scope, &prototype, "getAll", 1, get_all);
    method(scope, &prototype, "has", 1, has);
    method(scope, &prototype, "set", 2, set);
    method(scope, &prototype, "sort", 0, sort);
    method(scope, &prototype, "toString", 0, to_string);
    method(scope, &prototype, "forEach", 1, for_each);
    method(scope, &prototype, "keys", 0, keys);
    method(scope, &prototype, "values", 0, values);
    let entries = bindings::function(scope, entries.map_fn_to(), "entries", 0);
    prototype.set(v8_str(scope, "entries").into(), entries.into());
    prototype.set_with_attr(
        v8::Symbol::get_iterator(scope).into(),
        entries.into(),
        v8::PropertyAttribute::DONT_ENUM,
    );
    define_global(scope, "URLSearchParams", template)
}

pub(in crate::js_v8) fn is_search_params(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<v8::Object>,
) -> bool {
    private(scope, object, QUERY).is_some()
}

/// The `searchParams` object of `url`, which has this query.
pub(super) fn of_url<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    url: v8::Local<v8::Object>,
    query: Option<&str>,
) -> Option<v8::Local<'s, v8::Object>> {
    let realm = scope.get_current_context().get_slot::<Realm>()?;
    let constructor = v8::Local::new(scope, &realm.search_params);
    let params = constructor.new_instance(scope, &[])?;
    url_changed(scope, params, query);
    let url = v8::Local::new(scope, url);
    set_private(scope, params, URL, url.into());
    Some(params)
}

/// The query of the URL that `params` belongs to changed.
pub(super) fn url_changed(
    scope: &mut v8::PinScope<'_, '_>,
    params: v8::Local<v8::Object>,
    query: Option<&str>,
) {
    let pairs = parse(query.unwrap_or_default());
    set_state(scope, params, QUERY, &serialize(&pairs));
}

fn parse(query: &str) -> Pairs {
    form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect()
}

fn serialize(pairs: &[(String, String)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

/// The list of `params`, which throws for anything but a `URLSearchParams`.
pub(super) fn pairs(
    scope: &mut v8::PinScope<'_, '_>,
    params: v8::Local<v8::Object>,
) -> Option<Pairs> {
    state(scope, params, QUERY).map(|query| parse(&query))
}

/// Replace the list, and with it the query of the `URL`, if any.
fn update(
    scope: &mut v8::PinScope<'_, '_>,
    params: v8::Local<v8::Object>,
    pairs: &[(String, String)],
) {
    let query = serialize(pairs);
    set_state(scope, params, QUERY, &query);
    if let Some(url) = private(scope, params, URL).and_then(|url| url.to_object(scope)) {
        interface::params_changed(scope, url, &query);
    }
}

fn construct(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if !args.is_construct_call() {
        let message = "Failed to construct 'URLSearchParams': Please use the 'new' operator, this DOM object constructor cannot be called as a function.";
        return type_error(scope, message);
    }
    let value = args.get(0);
    let pairs = if value.is_undefined() {
        Some(Pairs::new())
    } else if let Ok(object) = v8::Local::<v8::Object>::try_from(value) {
        init::from_object(scope, object)
    } else {
        string(scope, value).map(|query| parse(query.strip_prefix('?').unwrap_or(&query)))
    };
    if let Some(pairs) = pairs {
        set_state(scope, args.this(), QUERY, &serialize(&pairs));
        rv.set(args.this().into());
    }
}

/// The list of `this` and `count` string arguments, for method `name`.
fn arguments<const N: usize>(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
    name: &str,
) -> Option<(Pairs, [String; N])> {
    let pairs = pairs(scope, args.this())?;
    let context = format!("execute '{name}' on 'URLSearchParams'");
    if !require_arguments(scope, args, &context, N as i32) {
        return None;
    }
    let mut strings = [const { String::new() }; N];
    for (index, slot) in strings.iter_mut().enumerate() {
        *slot = string(scope, args.get(index as i32))?;
    }
    Some((pairs, strings))
}

/// The optional second argument of `has` and `delete`.
fn optional_value(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<Option<String>> {
    if args.get(1).is_undefined() {
        return Some(None);
    }
    string(scope, args.get(1)).map(Some)
}

fn get_size(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(pairs) = pairs(scope, args.this()) {
        rv.set_uint32(pairs.len() as u32);
    }
}

fn append(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if let Some((mut pairs, [name, value])) = arguments(scope, &args, "append") {
        pairs.push((name, value));
        update(scope, args.this(), &pairs);
    }
}

fn delete(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if let Some((mut pairs, [name])) = arguments(scope, &args, "delete")
        && let Some(value) = optional_value(scope, &args)
    {
        pairs.retain(|pair| pair.0 != name || value.as_ref().is_some_and(|value| pair.1 != *value));
        update(scope, args.this(), &pairs);
    }
}

fn get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some((pairs, [name])) = arguments(scope, &args, "get") {
        match pairs.iter().find(|pair| pair.0 == name) {
            Some((_, value)) => rv.set(v8_str(scope, value).into()),
            None => rv.set_null(),
        }
    }
}

fn get_all(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some((pairs, [name])) = arguments(scope, &args, "getAll") {
        let values: Vec<v8::Local<v8::Value>> = pairs
            .iter()
            .filter(|pair| pair.0 == name)
            .map(|(_, value)| v8_str(scope, value).into())
            .collect();
        rv.set(v8::Array::new_with_elements(scope, &values).into());
    }
}

fn has(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some((pairs, [name])) = arguments(scope, &args, "has")
        && let Some(value) = optional_value(scope, &args)
    {
        rv.set_bool(
            pairs
                .iter()
                .any(|pair| pair.0 == name && value.as_ref().is_none_or(|value| pair.1 == *value)),
        );
    }
}

fn set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    if let Some((mut pairs, [name, value])) = arguments(scope, &args, "set") {
        match pairs.iter().position(|pair| pair.0 == name) {
            None => pairs.push((name, value)),
            Some(first) => {
                let mut index = 0;
                pairs.retain(|pair| {
                    index += 1;
                    index - 1 <= first || pair.0 != name
                });
                pairs[first].1 = value;
            }
        }
        update(scope, args.this(), &pairs);
    }
}

fn sort(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    if let Some(mut pairs) = pairs(scope, args.this()) {
        // By code units, and stable.
        pairs.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
        update(scope, args.this(), &pairs);
    }
}

fn to_string(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(query) = state(scope, args.this(), QUERY) {
        rv.set(v8_str(scope, &query).into());
    }
}

fn for_each(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let this = args.this();
    if pairs(scope, this).is_none() {
        return;
    }
    let Ok(callback) = v8::Local::<v8::Function>::try_from(args.get(0)) else {
        let message = "Failed to execute 'forEach' on 'URLSearchParams': The callback provided as parameter 1 is not a function.";
        return type_error(scope, message);
    };
    let mut index = 0;
    // The callback may change the list.
    while let Some((name, value)) = pairs(scope, this).and_then(|p| p.into_iter().nth(index)) {
        let arguments = [
            v8_str(scope, &value).into(),
            v8_str(scope, &name).into(),
            this.into(),
        ];
        if callback.call(scope, args.get(1), &arguments).is_none() {
            return;
        }
        index += 1;
    }
}

fn iterate(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
    rv: &mut v8::ReturnValue,
    kind: Kind,
) {
    if pairs(scope, args.this()).is_some() {
        rv.set(iterator::create(scope, args.this(), kind).into());
    }
}

fn entries(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    iterate(scope, &args, &mut rv, Kind::Entries);
}

fn keys(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    iterate(scope, &args, &mut rv, Kind::Keys);
}

fn values(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    iterate(scope, &args, &mut rv, Kind::Values);
}
