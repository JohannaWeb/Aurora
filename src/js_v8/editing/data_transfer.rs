//! `DataTransfer`, what clipboard events carry: texts by their type. There
//! are no files in it yet.
//! <https://html.spec.whatwg.org/multipage/dnd.html#the-datatransfer-interface>

use crate::js_v8::location::accessor;
use crate::js_v8::navigator::interface::{expose, operation};
use crate::js_v8::node_create::v8_str;
use crate::js_v8::receiver::in_own_window;
use crate::js_v8::templates::throw_illegal_invocation;

type Scope<'a, 's, 'p> = &'a mut v8::PinScope<'s, 'p>;
type Object<'s> = v8::Local<'s, v8::Object>;

/// The texts are in a hidden array: a type, its text, the next type, …
const ENTRIES: &str = "aurora.DataTransfer.entries";
const READ_ONLY: &str = "aurora.DataTransfer.readOnly";

struct Intrinsic(v8::Global<v8::Function>);

fn key<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str) -> v8::Local<'s, v8::Private> {
    let name = v8_str(scope, name);
    v8::Private::for_api(scope, Some(name))
}

pub(in crate::js_v8) fn install(scope: Scope) {
    let template = v8::FunctionTemplate::new(scope, construct);
    let class_name = v8_str(scope, "DataTransfer");
    template.set_class_name(class_name);
    template.read_only_prototype();
    template.prototype_template(scope).set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        class_name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    let context = scope.get_current_context();
    let global = context.global(scope);
    let Some(prototype) = expose(scope, global, template, "DataTransfer") else {
        return;
    };
    for (name, getter) in [
        ("types", in_own_window(types)),
        ("items", in_own_window(items)),
        ("files", in_own_window(files)),
    ] {
        accessor(scope, prototype, name, getter, None, None, true);
    }
    operation(scope, prototype, "getData", 1, get_data, None);
    operation(scope, prototype, "setData", 2, set_data, None);
    operation(scope, prototype, "clearData", 0, clear_data, None);
    if let Some(constructor) = template.get_function(scope) {
        let constructor = v8::Global::new(scope, constructor);
        context.set_slot(std::rc::Rc::new(Intrinsic(constructor)));
    }
}

/// A `DataTransfer` with these texts. The page can't change a `read_only` one.
pub(super) fn create<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    texts: &[(&str, &str)],
    read_only: bool,
) -> Option<Object<'s>> {
    let intrinsic = scope.get_current_context().get_slot::<Intrinsic>()?;
    let object = v8::Local::new(scope, &intrinsic.0).new_instance(scope, &[])?;
    let texts: Vec<(String, String)> = texts
        .iter()
        .map(|(kind, text)| ((*kind).to_owned(), (*text).to_owned()))
        .collect();
    store(scope, object, &texts);
    if read_only {
        let key = key(scope, READ_ONLY);
        let yes = v8::Boolean::new(scope, true);
        object.set_private(scope, key, yes.into());
    }
    Some(object)
}

/// The text of a type in it.
pub(super) fn get(scope: Scope, object: Object<'_>, kind: &str) -> Option<String> {
    let texts = entries(scope, object)?;
    let found = texts.into_iter().find(|(known, _)| known == kind)?;
    Some(found.1)
}

fn store(scope: Scope, object: Object<'_>, texts: &[(String, String)]) {
    let flat: Vec<v8::Local<v8::Value>> = texts
        .iter()
        .flat_map(|(kind, text)| [kind, text])
        .map(|text| v8_str(scope, text).into())
        .collect();
    let array = v8::Array::new_with_elements(scope, &flat);
    let key = key(scope, ENTRIES);
    object.set_private(scope, key, array.into());
}

/// `None` if this is no `DataTransfer`.
fn entries(scope: Scope, object: Object<'_>) -> Option<Vec<(String, String)>> {
    let key = key(scope, ENTRIES);
    let array = object.get_private(scope, key)?;
    let array = v8::Local::<v8::Array>::try_from(array).ok()?;
    let text = |index| {
        array
            .get_index(scope, index)
            .map(|text| text.to_rust_string_lossy(scope))
    };
    let mut texts = Vec::new();
    for index in 0..array.length() / 2 {
        texts.push((text(index * 2)?, text(index * 2 + 1)?));
    }
    Some(texts)
}

fn construct(scope: Scope, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    if !args.is_construct_call() {
        let message = v8_str(
            scope,
            "Failed to construct 'DataTransfer': Please use the 'new' operator",
        );
        let error = v8::Exception::type_error(scope, message);
        scope.throw_exception(error);
        return;
    }
    let this = args.this();
    store(scope, this, &[]);
    // Of drags, which there are none of.
    for (name, value) in [("dropEffect", "none"), ("effectAllowed", "none")] {
        let (name, value) = (v8_str(scope, name), v8_str(scope, value));
        this.set(scope, name.into(), value.into());
    }
}

/// The texts of `this`, or an exception.
fn receiver(scope: Scope, args: &v8::FunctionCallbackArguments) -> Option<Vec<(String, String)>> {
    let texts = entries(scope, args.this());
    if texts.is_none() {
        throw_illegal_invocation(scope);
    }
    texts
}

/// The type an argument names, some of which have short names.
fn kind(scope: Scope, argument: v8::Local<v8::Value>) -> Option<String> {
    let kind = argument.to_string(scope)?.to_rust_string_lossy(scope);
    Some(match kind.to_ascii_lowercase().as_str() {
        "text" => "text/plain".into(),
        "url" => "text/uri-list".into(),
        kind => kind.into(),
    })
}

fn get_data(scope: Scope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    let Some(texts) = receiver(scope, &args) else {
        return;
    };
    if let Some(kind) = kind(scope, args.get(0)) {
        let text = texts.into_iter().find(|(known, _)| *known == kind);
        rv.set(v8_str(scope, &text.unwrap_or_default().1).into());
    }
}

fn is_read_only(scope: Scope, object: Object<'_>) -> bool {
    let key = key(scope, READ_ONLY);
    object
        .get_private(scope, key)
        .is_some_and(|flag| flag.is_true())
}

fn set_data(scope: Scope, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(mut texts) = receiver(scope, &args) else {
        return;
    };
    let Some(kind) = kind(scope, args.get(0)) else {
        return;
    };
    let Some(text) = args.get(1).to_string(scope) else {
        return;
    };
    let text = text.to_rust_string_lossy(scope);
    if !is_read_only(scope, args.this()) {
        texts.retain(|(known, _)| *known != kind);
        texts.push((kind, text));
        store(scope, args.this(), &texts);
    }
}

fn clear_data(scope: Scope, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Some(mut texts) = receiver(scope, &args) else {
        return;
    };
    if args.get(0).is_undefined() {
        texts.clear();
    } else if let Some(kind) = kind(scope, args.get(0)) {
        texts.retain(|(known, _)| *known != kind);
    }
    if !is_read_only(scope, args.this()) {
        store(scope, args.this(), &texts);
    }
}

fn types(scope: Scope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    let Some(texts) = receiver(scope, &args) else {
        return;
    };
    let types: Vec<v8::Local<v8::Value>> = texts
        .iter()
        .map(|(kind, _)| v8_str(scope, kind).into())
        .collect();
    let types = v8::Array::new_with_elements(scope, &types);
    types.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    rv.set(types.into());
}

fn files(scope: Scope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    if receiver(scope, &args).is_some() {
        let none = v8::Array::new(scope, 0);
        none.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        rv.set(none.into());
    }
}

/// An array instead of a `DataTransferItemList`, of what is needed to read
/// the texts.
fn items(scope: Scope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    let Some(texts) = receiver(scope, &args) else {
        return;
    };
    let mut items: Vec<v8::Local<v8::Value>> = Vec::new();
    for (kind, text) in &texts {
        let item = v8::Object::new(scope);
        let text = v8_str(scope, text);
        let read = v8::Function::builder(get_as_string)
            .data(text.into())
            .build(scope);
        let file = v8::Function::new(
            scope,
            |scope: Scope, _: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
                rv.set(v8::null(scope).into());
            },
        );
        let (Some(read), Some(file)) = (read, file) else {
            return;
        };
        for (name, value) in [
            ("kind", v8_str(scope, "string").into()),
            ("type", v8_str(scope, kind).into()),
            ("getAsString", read.into()),
            ("getAsFile", file.into()),
        ] {
            let name = v8_str(scope, name);
            item.set(scope, name.into(), value);
        }
        items.push(item.into());
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

/// `getAsString(callback)`: the text comes in a microtask.
fn get_as_string(scope: Scope, args: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let Ok(callback) = v8::Local::<v8::Function>::try_from(args.get(0)) else {
        return;
    };
    let (Some(resolver), text) = (v8::PromiseResolver::new(scope), args.data()) else {
        return;
    };
    resolver.resolve(scope, text);
    resolver.get_promise(scope).then(scope, callback);
}
