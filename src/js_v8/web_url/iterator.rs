//! Interfaces that script can iterate over as pairs of strings:
//! <https://webidl.spec.whatwg.org/#idl-iterable>.

use super::{Pairs, method, private, set_private, type_error};
use crate::js_v8::bindings;
use crate::js_v8::node_create::v8_str;
use std::marker::PhantomData;
use v8::MapFnTo;

pub(in crate::js_v8) trait PairIterable: 'static {
    const NAME: &'static str;

    /// The pairs of `this`. Throws, and returns `None`, for an object of
    /// another interface.
    fn pairs(scope: &mut v8::PinScope<'_, '_>, this: v8::Local<v8::Object>) -> Option<Pairs>;
}

#[derive(Clone, Copy)]
enum Kind {
    Entries,
    Keys,
    Values,
}

/// The prototype of the current realm's iterators over an `I`.
struct Prototype<I>(v8::Global<v8::Object>, PhantomData<I>);

const TARGET: &str = "Iterator.target";
const KIND: &str = "Iterator.kind";
const INDEX: &str = "Iterator.index";

/// Adds `forEach`, `keys`, `values`, `entries` and `[Symbol.iterator]`.
pub(in crate::js_v8) fn install<I: PairIterable>(
    scope: &mut v8::PinScope<'_, '_>,
    prototype: &v8::Template,
) {
    method(scope, prototype, "forEach", 1, for_each::<I>);
    method(scope, prototype, "keys", 0, keys::<I>);
    method(scope, prototype, "values", 0, values::<I>);
    let entries = bindings::function(scope, entries::<I>.map_fn_to(), "entries", 0);
    prototype.set(v8_str(scope, "entries").into(), entries.into());
    prototype.set_with_attr(
        v8::Symbol::get_iterator(scope).into(),
        entries.into(),
        v8::PropertyAttribute::DONT_ENUM,
    );
    let prototype = iterator_prototype::<I>(scope);
    let prototype = Prototype::<I>(v8::Global::new(scope, prototype), PhantomData);
    let context = scope.get_current_context();
    context.set_slot(std::rc::Rc::new(prototype));
}

/// The iterators' prototype, which inherits from %IteratorPrototype%.
fn iterator_prototype<'s, I: PairIterable>(
    scope: &mut v8::PinScope<'s, '_>,
) -> v8::Local<'s, v8::Object> {
    let template = v8::ObjectTemplate::new(scope);
    method(scope, &template, "next", 0, next::<I>);
    template.set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        v8_str(scope, &format!("{} Iterator", I::NAME)).into(),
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

fn create<I: PairIterable>(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
    rv: &mut v8::ReturnValue,
    kind: Kind,
) {
    let target = args.this();
    if I::pairs(scope, target).is_none() {
        return;
    }
    let iterator = v8::Object::new(scope);
    if let Some(prototype) = scope.get_current_context().get_slot::<Prototype<I>>() {
        let prototype = v8::Local::new(scope, &prototype.0);
        iterator.set_prototype(scope, prototype.into());
    }
    let kind = v8::Integer::new(scope, kind as i32);
    let start = v8::Integer::new(scope, 0);
    let target = v8::Local::new(scope, target);
    set_private(scope, iterator, TARGET, target.into());
    set_private(scope, iterator, KIND, kind.into());
    set_private(scope, iterator, INDEX, start.into());
    rv.set(iterator.into());
}

fn next<I: PairIterable>(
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
    let Some(pairs) = I::pairs(scope, target) else {
        return;
    };
    let pair = pairs.into_iter().nth(index as usize);
    let pair = pair.map(|(name, value)| (v8_str(scope, &name), v8_str(scope, &value)));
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

fn for_each<I: PairIterable>(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let this = args.this();
    if I::pairs(scope, this).is_none() {
        return;
    }
    let Ok(callback) = v8::Local::<v8::Function>::try_from(args.get(0)) else {
        let message = format!(
            "Failed to execute 'forEach' on '{}': The callback provided as parameter 1 is not a function.",
            I::NAME
        );
        return type_error(scope, &message);
    };
    let mut index = 0;
    // The callback may change the list.
    while let Some((name, value)) = I::pairs(scope, this).and_then(|p| p.into_iter().nth(index)) {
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

fn entries<I: PairIterable>(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    create::<I>(scope, &args, &mut rv, Kind::Entries);
}

fn keys<I: PairIterable>(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    create::<I>(scope, &args, &mut rv, Kind::Keys);
}

fn values<I: PairIterable>(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    create::<I>(scope, &args, &mut rv, Kind::Values);
}
