//! Native `MediaError`:
//! <https://html.spec.whatwg.org/multipage/media.html#mediaerror>.

use crate::js_v8::location::interface_template;
use crate::js_v8::node_create::v8_str;
use crate::js_v8::receiver::in_own_window;
use crate::media::element::MediaError;

const CODES: [(&str, i32); 4] = [
    ("MEDIA_ERR_ABORTED", 1),
    ("MEDIA_ERR_NETWORK", 2),
    ("MEDIA_ERR_DECODE", 3),
    ("MEDIA_ERR_SRC_NOT_SUPPORTED", 4),
];

/// The interface's prototype, for making instances.
struct Prototype(v8::Global<v8::Object>);

fn private_key<'s>(scope: &mut v8::PinScope<'s, '_>, field: &str) -> v8::Local<'s, v8::Private> {
    let name = v8_str(scope, &format!("aurora.MediaError.{field}"));
    v8::Private::for_api(scope, Some(name))
}

pub(super) fn install(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>) {
    let template = interface_template(scope, "MediaError");
    let prototype = template.prototype_template(scope);
    for field in ["code", "message"] {
        let getter = v8::FunctionTemplate::builder_raw(in_own_window(get_field))
            .data(v8_str(scope, field).into())
            .constructor_behavior(v8::ConstructorBehavior::Throw)
            .build(scope);
        getter.set_class_name(v8_str(scope, &format!("get {field}")));
        prototype.set_accessor_property(
            v8_str(scope, field).into(),
            Some(getter),
            None,
            v8::PropertyAttribute::NONE,
        );
    }
    for (name, code) in CODES {
        let code = v8::Integer::new(scope, code);
        let name = v8_str(scope, name);
        for object in [&*template as &v8::Template, &*prototype] {
            let constant = v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_DELETE;
            object.set_with_attr(name.into(), code.into(), constant);
        }
    }
    let constructor = template.get_function(scope).expect("MediaError");
    let name = v8_str(scope, "MediaError");
    let attributes = v8::PropertyAttribute::DONT_ENUM;
    global.define_own_property(scope, name.into(), constructor.into(), attributes);
    let key = v8_str(scope, "prototype");
    if let Some(prototype) = constructor
        .get(scope, key.into())
        .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
    {
        let prototype = Prototype(v8::Global::new(scope, prototype));
        let context = scope.get_current_context();
        context.set_slot(std::rc::Rc::new(prototype));
    }
}

pub(super) fn create<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    error: &MediaError,
) -> v8::Local<'s, v8::Object> {
    let object = v8::Object::new(scope);
    let context = scope.get_current_context();
    if let Some(prototype) = context.get_slot::<Prototype>() {
        let prototype = v8::Local::new(scope, &prototype.0);
        object.set_prototype(scope, prototype.into());
    }
    let key = private_key(scope, "code");
    let code = v8::Integer::new(scope, error.code as i32);
    object.set_private(scope, key, code.into());
    let key = private_key(scope, "message");
    let message = v8_str(scope, &error.message);
    object.set_private(scope, key, message.into());
    object
}

fn get_field(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let field = args.data().to_rust_string_lossy(scope);
    let key = private_key(scope, &field);
    let this = args.this();
    match this.get_private(scope, key) {
        Some(value) if !value.is_undefined() => rv.set(value),
        _ => crate::js_v8::runtime::type_error(scope, "Illegal invocation"),
    }
}
