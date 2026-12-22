//! `URL`: <https://url.spec.whatwg.org/#url-class>.

use super::{
    Realm, constructor_template, define_global, method, private, require_arguments, search_params,
    set_state, state, string, type_error,
};
use crate::js_v8::bindings;
use crate::js_v8::node_create::v8_str;
use url::{Url, quirks};
use v8::MapFnTo;

/// The private that holds the serialized URL.
const HREF: &str = "URL.href";
/// The private that holds the `searchParams` object, once script asked for it.
const PARAMS: &str = "URL.searchParams";

type Getter = fn(&Url) -> String;
/// Returns whether the value was usable. Only `href` minds if it was not.
type Setter = fn(&mut Url, &str) -> bool;

const ATTRIBUTES: [(&str, Getter, Option<Setter>); 11] = [
    (
        "href",
        |url| quirks::href(url).into(),
        Some(|url, value| quirks::set_href(url, value).is_ok()),
    ),
    ("origin", quirks::origin, None),
    (
        "protocol",
        |url| quirks::protocol(url).into(),
        Some(|url, value| quirks::set_protocol(url, value).is_ok()),
    ),
    (
        "username",
        |url| quirks::username(url).into(),
        Some(|url, value| quirks::set_username(url, value).is_ok()),
    ),
    (
        "password",
        |url| quirks::password(url).into(),
        Some(|url, value| quirks::set_password(url, value).is_ok()),
    ),
    (
        "host",
        |url| quirks::host(url).into(),
        Some(|url, value| quirks::set_host(url, value).is_ok()),
    ),
    (
        "hostname",
        |url| quirks::hostname(url).into(),
        Some(|url, value| quirks::set_hostname(url, value).is_ok()),
    ),
    (
        "port",
        |url| quirks::port(url).into(),
        Some(|url, value| quirks::set_port(url, value).is_ok()),
    ),
    (
        "pathname",
        |url| quirks::pathname(url).into(),
        Some(|url, value| {
            quirks::set_pathname(url, value);
            true
        }),
    ),
    (
        "search",
        |url| quirks::search(url).into(),
        Some(|url, value| {
            quirks::set_search(url, value);
            true
        }),
    ),
    (
        "hash",
        |url| quirks::hash(url).into(),
        Some(|url, value| {
            quirks::set_hash(url, value);
            true
        }),
    ),
];

pub(super) fn install<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Function> {
    let template = constructor_template(scope, "URL", 1, construct);
    let prototype = template.prototype_template(scope);
    for (index, (name, _, setter)) in ATTRIBUTES.iter().enumerate() {
        let data = v8::Integer::new(scope, index as i32);
        let accessor = |callback: v8::FunctionCallback, prefix: &str, length| {
            let function = v8::FunctionTemplate::builder_raw(callback)
                .data(data.into())
                .length(length)
                .constructor_behavior(v8::ConstructorBehavior::Throw)
                .build(scope);
            function.set_class_name(v8_str(scope, &format!("{prefix} {name}")));
            function.remove_prototype();
            function
        };
        let getter = accessor(get_attribute.map_fn_to(), "get", 0);
        let setter = setter.map(|_| accessor(set_attribute.map_fn_to(), "set", 1));
        let attributes = v8::PropertyAttribute::NONE;
        let name = v8_str(scope, name).into();
        prototype.set_accessor_property(name, Some(getter), setter, attributes);
    }
    let getter = bindings::function(scope, get_params.map_fn_to(), "get searchParams", 0);
    prototype.set_accessor_property(
        v8_str(scope, "searchParams").into(),
        Some(getter),
        None,
        v8::PropertyAttribute::NONE,
    );
    method(scope, &prototype, "toString", 0, to_string);
    method(scope, &prototype, "toJSON", 0, to_string);
    method(scope, &template, "canParse", 1, can_parse);
    method(scope, &template, "parse", 1, parse_static);
    define_global(scope, "URL", template)
}

/// The API URL parser. The outer `None` means that an exception is pending.
fn parse(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<Option<Url>> {
    let url = string(scope, args.get(0))?;
    if args.get(1).is_undefined() {
        return Some(Url::parse(&url).ok());
    }
    let base = string(scope, args.get(1))?;
    Some(Url::parse(&base).and_then(|base| base.join(&url)).ok())
}

fn construct(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if !args.is_construct_call() {
        let message = "Failed to construct 'URL': Please use the 'new' operator, this DOM object constructor cannot be called as a function.";
        return type_error(scope, message);
    }
    if !require_arguments(scope, &args, "construct 'URL'", 1) {
        return;
    }
    match parse(scope, &args) {
        None => {}
        Some(None) => type_error(scope, "Failed to construct 'URL': Invalid URL"),
        Some(Some(url)) => {
            set_state(scope, args.this(), HREF, url.as_str());
            rv.set(args.this().into());
        }
    }
}

fn can_parse(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if require_arguments(scope, &args, "execute 'canParse' on 'URL'", 1)
        && let Some(url) = parse(scope, &args)
    {
        rv.set_bool(url.is_some());
    }
}

/// `URL.parse()`.
fn parse_static(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if !require_arguments(scope, &args, "execute 'parse' on 'URL'", 1) {
        return;
    }
    let Some(url) = parse(scope, &args) else {
        return;
    };
    rv.set_null();
    if let Some(url) = url
        && let Some(realm) = scope.get_current_context().get_slot::<Realm>()
    {
        let constructor = v8::Local::new(scope, &realm.url);
        let href = v8_str(scope, url.as_str());
        if let Some(object) = constructor.new_instance(scope, &[href.into()]) {
            rv.set(object.into());
        }
    }
}

/// The URL of `this`, which throws for anything but a `URL`.
fn this_url(scope: &mut v8::PinScope<'_, '_>, this: v8::Local<v8::Object>) -> Option<Url> {
    let href = state(scope, this, HREF)?;
    Url::parse(&href).ok()
}

fn get_attribute(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let index = args.data().uint32_value(scope).unwrap_or(0) as usize;
    if let Some(url) = this_url(scope, args.this()) {
        let value = (ATTRIBUTES[index].1)(&url);
        rv.set(v8_str(scope, &value).into());
    }
}

fn set_attribute(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let index = args.data().uint32_value(scope).unwrap_or(0) as usize;
    let (name, _, Some(set)) = ATTRIBUTES[index] else {
        return;
    };
    let this = args.this();
    let Some(mut url) = this_url(scope, this) else {
        return;
    };
    let Some(value) = string(scope, args.get(0)) else {
        return;
    };
    if !set(&mut url, &value) {
        if name == "href" {
            let message = "Failed to set the 'href' property on 'URL': Invalid URL";
            type_error(scope, message);
        }
        return;
    }
    set_state(scope, this, HREF, url.as_str());
    if matches!(name, "href" | "search")
        && let Some(params) = private(scope, this, PARAMS)
        && let Some(params) = params.to_object(scope)
    {
        search_params::url_changed(scope, params, url.query());
    }
}

fn get_params(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let this = args.this();
    let Some(url) = this_url(scope, this) else {
        return;
    };
    if let Some(params) = private(scope, this, PARAMS) {
        return rv.set(params);
    }
    if let Some(params) = search_params::of_url(scope, this, url.query()) {
        super::set_private(scope, this, PARAMS, params.into());
        rv.set(params.into());
    }
}

/// `toString()` and `toJSON()`.
fn to_string(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(href) = state(scope, args.this(), HREF) {
        rv.set(v8_str(scope, &href).into());
    }
}

/// The list of a URL's `searchParams` changed to `query`.
pub(super) fn params_changed(
    scope: &mut v8::PinScope<'_, '_>,
    url: v8::Local<v8::Object>,
    query: &str,
) {
    let Some(mut parsed) = this_url(scope, url) else {
        return;
    };
    parsed.set_query((!query.is_empty()).then_some(query));
    set_state(scope, url, HREF, parsed.as_str());
}
