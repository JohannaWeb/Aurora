//! Native `Headers`: <https://fetch.spec.whatwg.org/#headers-class>.
//!
//! The list is a private string in `application/x-www-form-urlencoded` form,
//! which is also how it goes to and comes from the network.

mod list;

use self::list::{combined, is_no_cors_safelisted, parse, serialize, sort_and_combine};
use crate::fetch::http::is_forbidden_request_header;
use crate::fetch::origin_policy::is_forbidden_response_header;
use crate::js_v8::internals;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::runtime::type_error;
use crate::js_v8::web_url::{
    PairIterable, Pairs, constructor_template, define_global, from_object, install_iteration,
    method, private, require_arguments, set_private, set_state, state, string,
};

const LIST: &str = "Headers.list";
const GUARD: &str = "Headers.guard";

/// Who may change the headers: <https://fetch.spec.whatwg.org/#concept-headers-guard>.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::js_v8::runtime) enum Guard {
    None,
    Request,
    RequestNoCors,
    Response,
    Immutable,
}

const GUARDS: [Guard; 5] = [
    Guard::None,
    Guard::Request,
    Guard::RequestNoCors,
    Guard::Response,
    Guard::Immutable,
];

/// The current realm's constructor.
struct Realm(v8::Global<v8::Function>);

struct Headers;

impl PairIterable for Headers {
    const NAME: &'static str = "Headers";

    fn pairs(scope: &mut v8::PinScope<'_, '_>, this: v8::Local<v8::Object>) -> Option<Pairs> {
        list(scope, this).map(|list| sort_and_combine(&list))
    }
}

pub(in crate::js_v8::runtime) fn install(scope: &mut v8::PinScope<'_, '_>) {
    internals::set_fn(scope, "__aurora_make_headers__", make);
    internals::set_fn(scope, "__aurora_encode_headers__", encode);
    internals::set_fn(scope, "__aurora_decode_headers__", decode);
    let template = constructor_template(scope, "Headers", 0, construct);
    let prototype = template.prototype_template(scope);
    method(scope, &prototype, "append", 2, append);
    method(scope, &prototype, "delete", 1, delete);
    method(scope, &prototype, "get", 1, get);
    method(scope, &prototype, "getSetCookie", 0, get_set_cookie);
    method(scope, &prototype, "has", 1, has);
    method(scope, &prototype, "set", 2, set);
    install_iteration::<Headers>(scope, &prototype);
    let constructor = define_global(scope, "Headers", template);
    let realm = Realm(v8::Global::new(scope, constructor));
    let context = scope.get_current_context();
    context.set_slot(std::rc::Rc::new(realm));
}

/// New headers with this guard, holding what `init` lists if there is one.
/// `None` with an exception pending if that throws.
pub(super) fn create<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    guard: Guard,
    init: Option<v8::Local<v8::Value>>,
) -> Option<v8::Local<'s, v8::Object>> {
    let realm = scope.get_current_context().get_slot::<Realm>()?;
    let constructor = v8::Local::new(scope, &realm.0);
    let headers = constructor.new_instance(scope, &[])?;
    set_guard(scope, headers, guard);
    if let Some(init) = init {
        fill(scope, headers, init)?;
    }
    Some(headers)
}

pub(super) fn set_guard(
    scope: &mut v8::PinScope<'_, '_>,
    headers: v8::Local<v8::Object>,
    guard: Guard,
) {
    let guard = v8::Integer::new(scope, guard as i32);
    set_private(scope, headers, GUARD, guard.into());
}

pub(super) fn guard(scope: &mut v8::PinScope<'_, '_>, headers: v8::Local<v8::Object>) -> Guard {
    private(scope, headers, GUARD)
        .and_then(|guard| guard.uint32_value(scope))
        .and_then(|guard| GUARDS.get(guard as usize).copied())
        .unwrap_or(Guard::None)
}

/// Adds the header unless there is one of this name.
pub(super) fn set_default(
    scope: &mut v8::PinScope<'_, '_>,
    headers: v8::Local<v8::Object>,
    name: &str,
    value: &str,
) -> Option<()> {
    if list(scope, headers)?.iter().any(|pair| pair.0 == name) {
        return Some(());
    }
    add(scope, headers, name, value)
}

fn list(scope: &mut v8::PinScope<'_, '_>, headers: v8::Local<v8::Object>) -> Option<Pairs> {
    state(scope, headers, LIST).map(|list| parse(&list))
}

fn store(
    scope: &mut v8::PinScope<'_, '_>,
    headers: v8::Local<v8::Object>,
    list: &[(String, String)],
) {
    set_state(scope, headers, LIST, &serialize(list));
}

/// A valid header name in lower case. Throws otherwise.
fn valid_name(scope: &mut v8::PinScope<'_, '_>, name: &str) -> Option<String> {
    match reqwest::header::HeaderName::from_bytes(name.as_bytes()) {
        Ok(name) => Some(name.as_str().to_string()),
        Err(_) => {
            type_error(scope, &format!("Invalid header name: '{name}'"));
            None
        }
    }
}

/// A valid header value without the space around it. Throws otherwise.
fn valid_value(scope: &mut v8::PinScope<'_, '_>, value: &str) -> Option<String> {
    let value = value.trim_matches(['\t', '\n', '\r', ' ']);
    if value.contains(['\0', '\n', '\r']) || value.chars().any(|c| c > '\u{ff}') {
        type_error(scope, "Invalid header value");
        return None;
    }
    Some(value.to_string())
}

/// Whether the guard lets script change `name`. Throws for headers nobody
/// may change.
fn may_change(
    scope: &mut v8::PinScope<'_, '_>,
    headers: v8::Local<v8::Object>,
    name: &str,
) -> Option<bool> {
    match guard(scope, headers) {
        Guard::Immutable => {
            type_error(scope, "Headers are immutable");
            None
        }
        Guard::Request | Guard::RequestNoCors => Some(!is_forbidden_request_header(name)),
        Guard::Response => Some(!is_forbidden_response_header(name)),
        Guard::None => Some(true),
    }
}

/// <https://fetch.spec.whatwg.org/#concept-headers-append>
fn add(
    scope: &mut v8::PinScope<'_, '_>,
    headers: v8::Local<v8::Object>,
    name: &str,
    value: &str,
) -> Option<()> {
    let (name, value) = (valid_name(scope, name)?, valid_value(scope, value)?);
    if !may_change(scope, headers, &name)? {
        return Some(());
    }
    let mut list = list(scope, headers)?;
    if guard(scope, headers) == Guard::RequestNoCors {
        let whole = match combined(&list, &name) {
            Some(known) => format!("{known}, {value}"),
            None => value.clone(),
        };
        if !is_no_cors_safelisted(&name, &whole) {
            return Some(());
        }
    }
    list.push((name, value));
    store(scope, headers, &list);
    Some(())
}

/// <https://fetch.spec.whatwg.org/#concept-headers-fill>
fn fill(
    scope: &mut v8::PinScope<'_, '_>,
    headers: v8::Local<v8::Object>,
    init: v8::Local<v8::Value>,
) -> Option<()> {
    let Ok(init) = v8::Local::<v8::Object>::try_from(init) else {
        type_error(
            scope,
            "The provided value is not of type '(record<ByteString, ByteString> or sequence<sequence<ByteString>>)'.",
        );
        return None;
    };
    for (name, value) in from_object(scope, init, "Failed to construct 'Headers'")? {
        add(scope, headers, &name, &value)?;
    }
    Some(())
}

fn construct(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if !args.is_construct_call() {
        let message = "Failed to construct 'Headers': Please use the 'new' operator, this DOM object constructor cannot be called as a function.";
        return type_error(scope, message);
    }
    store(scope, args.this(), &[]);
    if !args.get(0).is_undefined() {
        fill(scope, args.this(), args.get(0));
    }
}

/// `(guard, init)` for the engine's scripts.
fn make(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let guard = match args.get(0).to_rust_string_lossy(scope).as_str() {
        "request" => Guard::Request,
        _ => Guard::Response,
    };
    let init = Some(args.get(1)).filter(|init| !init.is_undefined());
    if let Some(headers) = create(scope, guard, init) {
        rv.set(headers.into());
    }
}

/// `(list)`: headers from a list the network encoded, if any.
fn decode(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(headers) = create(scope, Guard::None, None) {
        let list = args.get(0);
        if list.is_string() {
            let list = parse(&list.to_rust_string_lossy(scope));
            store(scope, headers, &list);
        }
        rv.set(headers.into());
    }
}

/// `(headers)`: the list as the network takes it.
fn encode(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Ok(headers) = v8::Local::<v8::Object>::try_from(args.get(0))
        && let Some(pairs) = Headers::pairs(scope, headers)
    {
        rv.set(v8_str(scope, &serialize(&pairs)).into());
    }
}

/// The list of `this`, and the arguments of method `name`, the first of
/// which is a header name. `None` with an exception pending if that throws.
fn arguments<const N: usize>(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
    name: &str,
) -> Option<(Pairs, [String; N])> {
    let list = list(scope, args.this())?;
    let context = format!("execute '{name}' on 'Headers'");
    if !require_arguments(scope, args, &context, N as i32) {
        return None;
    }
    let mut strings = [const { String::new() }; N];
    for (index, slot) in strings.iter_mut().enumerate() {
        *slot = string(scope, args.get(index as i32))?;
    }
    strings[0] = valid_name(scope, &strings[0])?;
    Some((list, strings))
}

fn append(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if let Some((_, [name, value])) = arguments(scope, &args, "append") {
        add(scope, args.this(), &name, &value);
    }
}

fn delete(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if let Some((mut list, [name])) = arguments(scope, &args, "delete")
        && may_change(scope, args.this(), &name) == Some(true)
    {
        list.retain(|pair| pair.0 != name);
        store(scope, args.this(), &list);
    }
}

fn get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some((list, [name])) = arguments(scope, &args, "get") {
        match combined(&list, &name) {
            Some(value) => rv.set(v8_str(scope, &value).into()),
            None => rv.set_null(),
        }
    }
}

fn get_set_cookie(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if let Some(list) = list(scope, args.this()) {
        let values: Vec<v8::Local<v8::Value>> = list
            .iter()
            .filter(|pair| pair.0 == "set-cookie")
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
    if let Some((list, [name])) = arguments(scope, &args, "has") {
        rv.set_bool(list.iter().any(|pair| pair.0 == name));
    }
}

fn set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let this = args.this();
    let Some((mut list, [name, value])) = arguments(scope, &args, "set") else {
        return;
    };
    let Some(value) = valid_value(scope, &value) else {
        return;
    };
    if may_change(scope, this, &name) != Some(true)
        || (guard(scope, this) == Guard::RequestNoCors && !is_no_cors_safelisted(&name, &value))
    {
        return;
    }
    match list.iter().position(|pair| pair.0 == name) {
        None => list.push((name, value)),
        Some(first) => {
            list[first].1 = value;
            let mut index = 0;
            list.retain(|pair| {
                index += 1;
                index - 1 <= first || pair.0 != name
            });
        }
    }
    store(scope, this, &list);
}
