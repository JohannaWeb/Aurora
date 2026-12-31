//! The collections' own properties: their nodes by index and by name.
//! <https://webidl.spec.whatwg.org/#legacy-platform-object-getownproperty>

use super::super::node_create::v8_str;
use super::super::registry::NodeRegistry;
use super::super::runtime::type_error;
use super::super::templates;
use super::{View, names, nodes, view_of};
use crate::dom::NodePtr;

type Args<'s> = v8::PropertyCallbackArguments<'s>;
type Name<'s> = v8::Local<'s, v8::Name>;

pub(super) fn indexed<'s>() -> v8::IndexedPropertyHandlerConfiguration<'s> {
    v8::IndexedPropertyHandlerConfiguration::new()
        .getter(indexed_get)
        .setter(indexed_set)
        .query(indexed_query)
        .deleter(indexed_delete)
        .enumerator(indexed_keys)
        .definer(indexed_define)
}

/// Non-masking: an element named `item` doesn't hide the method.
pub(super) fn named<'s>() -> v8::NamedPropertyHandlerConfiguration<'s> {
    v8::NamedPropertyHandlerConfiguration::new()
        .getter(named_get)
        .setter(named_set)
        .query(named_query)
        .deleter(named_delete)
        .enumerator(named_keys)
        .definer(named_define)
        .flags(
            v8::PropertyHandlerFlags::NON_MASKING
                | v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS,
        )
}

fn indexed_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: Args<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let node = nodes(scope, args.holder())
        .filter(|nodes| index < nodes.length())
        .and_then(|nodes| nodes.get_index(scope, index));
    let Some(node) = node else {
        return v8::Intercepted::kNo;
    };
    rv.set(node);
    v8::Intercepted::kYes
}

fn has_index(scope: &mut v8::PinScope<'_, '_>, args: &Args<'_>, index: u32) -> bool {
    nodes(scope, args.holder()).is_some_and(|nodes| index < nodes.length())
}

fn indexed_query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: Args<'s>,
    mut rv: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    if !has_index(scope, &args, index) {
        return v8::Intercepted::kNo;
    }
    rv.set_uint32(v8::PropertyAttribute::READ_ONLY.as_u32());
    v8::Intercepted::kYes
}

fn indexed_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: Args<'s>,
    mut rv: v8::ReturnValue<v8::Array>,
) {
    let count = nodes(scope, args.holder()).map_or(0, |nodes| nodes.length());
    let keys: Vec<v8::Local<v8::Value>> = (0..count)
        .map(|index| v8::Integer::new_from_unsigned(scope, index).into())
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &keys));
}

fn indexed_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    _: v8::Local<'s, v8::Value>,
    args: Args<'s>,
    _: v8::ReturnValue<()>,
) -> v8::Intercepted {
    let action = format!("set an indexed property [{index}] on");
    refuse(scope, &args, &action, "Indexed property setter", false)
}

fn indexed_define<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    _: &v8::PropertyDescriptor,
    args: Args<'s>,
    _: v8::ReturnValue<()>,
) -> v8::Intercepted {
    let action = format!("set an indexed property [{index}] on");
    refuse(scope, &args, &action, "Index property setter", true)
}

fn indexed_delete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    index: u32,
    args: Args<'s>,
    mut rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    if !has_index(scope, &args, index) {
        return v8::Intercepted::kNo;
    }
    rv.set_bool(false);
    let action = format!("delete an indexed property [{index}] from");
    refuse(scope, &args, &action, "Index property deleter", false)
}

/// The first node that can be found by `name`.
pub(super) fn find<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    collection: v8::Local<v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let attributes = view_of(scope, collection)? == View::Attributes;
    if !attributes && !crate::dom::may_be_named(name) {
        return None;
    }
    let nodes = nodes(scope, collection)?;
    (0..nodes.length()).find_map(|index| {
        let wrapper = nodes.get_index(scope, index)?;
        let found = names(&node_of(scope, wrapper)?).iter().any(|n| n == name);
        found.then_some(wrapper)
    })
}

/// The DOM node behind a wrapper of any of this isolate's windows.
fn node_of(scope: &mut v8::PinScope<'_, '_>, wrapper: v8::Local<v8::Value>) -> Option<NodePtr> {
    let wrapper = v8::Local::<v8::Object>::try_from(wrapper).ok()?;
    let context = wrapper.get_creation_context(scope)?;
    let registry = context.get_slot::<NodeRegistry>()?;
    let scope = &mut v8::ContextScope::new(scope, context);
    registry.lookup(templates::node_id(scope, wrapper)?)
}

fn named_get<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: Name<'s>,
    args: Args<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let name = name.to_rust_string_lossy(scope);
    let Some(node) = find(scope, args.holder(), &name) else {
        return v8::Intercepted::kNo;
    };
    rv.set(node);
    v8::Intercepted::kYes
}

fn has_name(scope: &mut v8::PinScope<'_, '_>, args: &Args<'_>, name: Name<'_>) -> bool {
    let name = name.to_rust_string_lossy(scope);
    find(scope, args.holder(), &name).is_some()
}

fn named_query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: Name<'s>,
    args: Args<'s>,
    mut rv: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    if !has_name(scope, &args, name) {
        return v8::Intercepted::kNo;
    }
    let attributes = v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM;
    rv.set_uint32(attributes.as_u32());
    v8::Intercepted::kYes
}

fn named_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: Args<'s>,
    mut rv: v8::ReturnValue<v8::Array>,
) {
    let mut found: Vec<String> = Vec::new();
    if let Some(nodes) = nodes(scope, args.holder()) {
        for index in 0..nodes.length() {
            let node = nodes.get_index(scope, index);
            for name in node.and_then(|n| node_of(scope, n)).iter().flat_map(names) {
                if !found.contains(&name) {
                    found.push(name);
                }
            }
        }
    }
    let keys: Vec<_> = found
        .iter()
        .map(|name| v8_str(scope, name).into())
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &keys));
}

fn named_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: Name<'s>,
    _: v8::Local<'s, v8::Value>,
    args: Args<'s>,
    _: v8::ReturnValue<()>,
) -> v8::Intercepted {
    if !has_name(scope, &args, name) {
        return v8::Intercepted::kNo;
    }
    let name = name.to_rust_string_lossy(scope);
    let action = format!("set a named property '{name}' on");
    refuse(scope, &args, &action, "Named property setter", false)
}

fn named_define<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: Name<'s>,
    _: &v8::PropertyDescriptor,
    args: Args<'s>,
    _: v8::ReturnValue<()>,
) -> v8::Intercepted {
    if !has_name(scope, &args, name) {
        return v8::Intercepted::kNo;
    }
    let name = name.to_rust_string_lossy(scope);
    let action = format!("set a named property '{name}' on");
    refuse(scope, &args, &action, "Named property setter", true)
}

fn named_delete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: Name<'s>,
    args: Args<'s>,
    mut rv: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    if !has_name(scope, &args, name) {
        return v8::Intercepted::kNo;
    }
    rv.set_bool(false);
    let name = name.to_rust_string_lossy(scope);
    let action = format!("delete a named property '{name}' from");
    refuse(scope, &args, &action, "Named property deleter", false)
}

/// Collections are read-only: strict code gets a `TypeError`, other code is
/// ignored. (rusty_v8 150 never says that code is strict, so for now only
/// `Object.defineProperty()` throws.)
fn refuse(
    scope: &mut v8::PinScope<'_, '_>,
    args: &Args<'_>,
    action: &str,
    what: &str,
    always: bool,
) -> v8::Intercepted {
    if always || args.should_throw_on_error() {
        let holder = args.holder();
        let interface = holder.get_constructor_name().to_rust_string_lossy(scope);
        let message = format!("Failed to {action} '{interface}': {what} is not supported.");
        type_error(scope, &message);
    }
    v8::Intercepted::kYes
}
