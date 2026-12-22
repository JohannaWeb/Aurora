//! The iterator objects of `URLSearchParams`:
//! <https://webidl.spec.whatwg.org/#es-default-iterator-object>.

use super::{Realm, method, private, search_params, set_private, type_error};
use crate::js_v8::node_create::v8_str;

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Entries,
    Keys,
    Values,
}

const TARGET: &str = "URLSearchParamsIterator.target";
const KIND: &str = "URLSearchParamsIterator.kind";
const INDEX: &str = "URLSearchParamsIterator.index";

/// The iterators' prototype, which inherits from %IteratorPrototype%.
pub(super) fn prototype<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let template = v8::ObjectTemplate::new(scope);
    method(scope, &template, "next", 0, next);
    template.set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        v8_str(scope, "URLSearchParams Iterator").into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    let prototype = template.new_instance(scope).expect("iterator prototype");
    // `[][Symbol.iterator]()` inherits from it, by way of the prototype of
    // array iterators.
    let array = v8::Array::new(scope, 0);
    let symbol = v8::Symbol::get_iterator(scope);
    if let Some(iterator) = array
        .get(scope, symbol.into())
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        .and_then(|function| function.call(scope, array.into(), &[]))
        .and_then(|iterator| iterator.to_object(scope))
        && let Some(parent) = iterator
            .get_prototype(scope)
            .and_then(|parent| parent.to_object(scope))
            .and_then(|parent| parent.get_prototype(scope))
    {
        prototype.set_prototype(scope, parent);
    }
    prototype
}

pub(super) fn create<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    target: v8::Local<v8::Object>,
    kind: Kind,
) -> v8::Local<'s, v8::Object> {
    let iterator = v8::Object::new(scope);
    if let Some(realm) = scope.get_current_context().get_slot::<Realm>() {
        let prototype = v8::Local::new(scope, &realm.iterator_prototype);
        iterator.set_prototype(scope, prototype.into());
    }
    let kind = v8::Integer::new(scope, kind as i32);
    let start = v8::Integer::new(scope, 0);
    let target = v8::Local::new(scope, target);
    set_private(scope, iterator, TARGET, target.into());
    set_private(scope, iterator, KIND, kind.into());
    set_private(scope, iterator, INDEX, start.into());
    iterator
}

fn next(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let this = args.this();
    let (Some(target), Some(kind), Some(index)) = (
        private(scope, this, TARGET).and_then(|target| target.to_object(scope)),
        private(scope, this, KIND).and_then(|kind| kind.uint32_value(scope)),
        private(scope, this, INDEX).and_then(|index| index.uint32_value(scope)),
    ) else {
        return type_error(scope, "Illegal invocation");
    };
    // The list is read anew, so changes made while iterating show.
    let pair = search_params::pairs(scope, target).and_then(|pairs| {
        let pair = pairs.into_iter().nth(index as usize);
        pair.map(|(name, value)| (v8_str(scope, &name), v8_str(scope, &value)))
    });
    let value: v8::Local<v8::Value> = match pair {
        None => v8::undefined(scope).into(),
        Some((name, value)) => {
            let index = v8::Integer::new_from_unsigned(scope, index + 1);
            set_private(scope, this, INDEX, index.into());
            if kind == Kind::Keys as u32 {
                name.into()
            } else if kind == Kind::Values as u32 {
                value.into()
            } else {
                v8::Array::new_with_elements(scope, &[name.into(), value.into()]).into()
            }
        }
    };
    let result = v8::Object::new(scope);
    let key = v8_str(scope, "value");
    result.create_data_property(scope, key.into(), value);
    let key = v8_str(scope, "done");
    let done = v8::Boolean::new(scope, pair.is_none());
    result.create_data_property(scope, key.into(), done.into());
    rv.set(result.into());
}
