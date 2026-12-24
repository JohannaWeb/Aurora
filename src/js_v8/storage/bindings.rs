use crate::js_v8::receiver::{Callback, in_own_window};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::js_v8::node_create::v8_str;
use crate::js_v8::registry::NodeRegistry;

use super::backing::StorageBacking;

struct IntrinsicStorage {
    local_instance: v8::Global<v8::Object>,
    local_backing: StorageBacking,
    session_instance: v8::Global<v8::Object>,
    session_backing: StorageBacking,
}

/// Install `Storage`, `globalThis.localStorage`, and `globalThis.sessionStorage`.
pub(in crate::js_v8) fn install<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    registry: &Rc<NodeRegistry>,
    local_fallback: Rc<RefCell<BTreeMap<String, String>>>,
    session_map: Rc<RefCell<BTreeMap<String, String>>>,
) {
    let ctor_template = v8::FunctionTemplate::new(scope, illegal_constructor);
    let class_name = v8_str(scope, "Storage");
    ctor_template.set_class_name(class_name);
    ctor_template.read_only_prototype();

    let proto = ctor_template.prototype_template(scope);
    let length_getter = v8::FunctionTemplate::builder_raw(in_own_window(get_length))
        .length(0)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    proto.set_accessor_property(
        v8_str(scope, "length").into(),
        Some(length_getter),
        None,
        v8::PropertyAttribute::NONE,
    );
    install_proto_method(scope, &proto, "key", 1, method_key);
    install_proto_method(scope, &proto, "getItem", 1, method_get_item);
    install_proto_method(scope, &proto, "setItem", 2, method_set_item);
    install_proto_method(scope, &proto, "removeItem", 1, method_remove_item);
    install_proto_method(scope, &proto, "clear", 0, method_clear);
    proto.set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        class_name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );

    let ctor_fn = ctor_template
        .get_function(scope)
        .expect("Storage constructor");
    global.set(scope, class_name.into(), ctor_fn.into());

    let proto_val = ctor_fn.get(scope, v8_str(scope, "prototype").into());
    let inst_template = v8::ObjectTemplate::new(scope);
    inst_template.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .getter(named_getter)
            .setter(named_setter)
            .deleter(named_deleter)
            .query(named_query)
            .enumerator(named_enumerator)
            .flags(
                v8::PropertyHandlerFlags::NON_MASKING
                    | v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS,
            ),
    );

    let local_obj = inst_template
        .new_instance(scope)
        .expect("localStorage instance");
    let session_obj = inst_template
        .new_instance(scope)
        .expect("sessionStorage instance");
    if let Some(proto_val) = proto_val {
        let _ = local_obj.set_prototype(scope, proto_val);
        let _ = session_obj.set_prototype(scope, proto_val);
    }

    if registry.frame_policy.opaque_origin {
        for name in ["localStorage", "sessionStorage"] {
            super::super::window_members::readonly(scope, global, name, opaque_storage);
        }
        return;
    }
    global.set(
        scope,
        v8_str(scope, "localStorage").into(),
        local_obj.into(),
    );
    global.set(
        scope,
        v8_str(scope, "sessionStorage").into(),
        session_obj.into(),
    );

    scope
        .get_current_context()
        .set_slot(Rc::new(IntrinsicStorage {
            local_instance: v8::Global::new(scope, local_obj),
            local_backing: StorageBacking::Local {
                registry: registry.clone(),
                fallback: local_fallback,
                store: registry.profile.storage().clone(),
            },
            session_instance: v8::Global::new(scope, session_obj),
            session_backing: StorageBacking::Session(session_map),
        }));
}

fn opaque_storage(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    super::super::dom_exception::throw_dom_exception(
        scope,
        "SecurityError",
        "Storage is unavailable for an opaque origin",
    );
}

fn install_proto_method(
    scope: &mut v8::PinScope<'_, '_>,
    proto: &v8::Local<'_, v8::ObjectTemplate>,
    name: &str,
    length: i32,
    callback: impl Callback,
) {
    let func = v8::FunctionTemplate::builder_raw(in_own_window(callback))
        .length(length)
        .constructor_behavior(v8::ConstructorBehavior::Throw)
        .build(scope);
    proto.set(v8_str(scope, name).into(), func.into());
}

fn illegal_constructor(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let msg = v8_str(scope, "Illegal constructor");
    let err = v8::Exception::type_error(scope, msg);
    scope.throw_exception(err);
}

fn resolve_storage(
    scope: &mut v8::PinScope<'_, '_>,
    obj: v8::Local<v8::Object>,
) -> Option<StorageBacking> {
    let context = scope.get_current_context();
    let slot = context.get_slot::<IntrinsicStorage>()?.clone();
    if v8::Local::new(scope, &slot.local_instance) == obj {
        Some(slot.local_backing.clone())
    } else if v8::Local::new(scope, &slot.session_instance) == obj {
        Some(slot.session_backing.clone())
    } else {
        None
    }
}

fn require_storage(
    scope: &mut v8::PinScope<'_, '_>,
    this: v8::Local<v8::Object>,
) -> Option<StorageBacking> {
    let backing = resolve_storage(scope, this);
    if backing.is_none() {
        let msg = v8_str(scope, "Illegal invocation");
        let err = v8::Exception::type_error(scope, msg);
        scope.throw_exception(err);
    }
    backing
}

fn get_length(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    retval.set(v8::Integer::new_from_unsigned(scope, backing.len() as u32).into());
}

fn method_key(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    let idx = args.get(0).uint32_value(scope).unwrap_or(0) as usize;
    match backing.key(idx) {
        Some(key) => retval.set(v8_str(scope, &key).into()),
        None => retval.set(v8::null(scope).into()),
    }
}

fn method_get_item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    let key = args.get(0).to_rust_string_lossy(scope);
    match backing.get_item(&key) {
        Some(val) => retval.set(v8_str(scope, &val).into()),
        None => retval.set(v8::null(scope).into()),
    }
}

fn throw_quota_exceeded(scope: &mut v8::PinScope<'_, '_>) {
    let msg = v8_str(scope, "QuotaExceededError: storage quota exceeded");
    let err = v8::Exception::error(scope, msg);
    if let Ok(obj) = v8::Local::<v8::Object>::try_from(err) {
        let name_key = v8_str(scope, "name");
        let name_val = v8_str(scope, "QuotaExceededError");
        let _ = obj.set(scope, name_key.into(), name_val.into());
    }
    scope.throw_exception(err);
}

fn method_set_item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    let key = args.get(0).to_rust_string_lossy(scope);
    let val = args.get(1).to_rust_string_lossy(scope);
    if backing.set_item(key, val).is_err() {
        throw_quota_exceeded(scope);
    }
}

fn method_remove_item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    let key = args.get(0).to_rust_string_lossy(scope);
    backing.remove_item(&key);
}

fn method_clear(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _retval: v8::ReturnValue,
) {
    let Some(backing) = require_storage(scope, args.this()) else {
        return;
    };
    backing.clear();
}

fn named_getter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(backing) = resolve_storage(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    let key = name.to_rust_string_lossy(scope);
    let Some(val) = backing.get_item(&key) else {
        return v8::Intercepted::kNo;
    };
    retval.set(v8_str(scope, &val).into());
    v8::Intercepted::kYes
}

fn named_setter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    value: v8::Local<v8::Value>,
    args: v8::PropertyCallbackArguments,
    _retval: v8::ReturnValue<()>,
) -> v8::Intercepted {
    let Some(backing) = resolve_storage(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    let key = name.to_rust_string_lossy(scope);
    let val = value.to_rust_string_lossy(scope);
    if backing.set_item(key, val).is_err() {
        throw_quota_exceeded(scope);
    }
    v8::Intercepted::kYes
}

fn named_deleter(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Boolean>,
) -> v8::Intercepted {
    let Some(backing) = resolve_storage(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    let key = name.to_rust_string_lossy(scope);
    backing.remove_item(&key);
    retval.set(v8::Boolean::new(scope, true));
    v8::Intercepted::kYes
}

fn named_query(
    scope: &mut v8::PinScope<'_, '_>,
    name: v8::Local<v8::Name>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    let Some(backing) = resolve_storage(scope, args.holder()) else {
        return v8::Intercepted::kNo;
    };
    let key = name.to_rust_string_lossy(scope);
    if backing.get_item(&key).is_some() {
        retval.set(v8::Integer::new(scope, 0));
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

fn named_enumerator(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::PropertyCallbackArguments,
    mut retval: v8::ReturnValue<v8::Array>,
) {
    let Some(backing) = resolve_storage(scope, args.holder()) else {
        return;
    };
    let keys: Vec<v8::Local<v8::Value>> = backing
        .keys()
        .iter()
        .map(|k| v8_str(scope, k).into())
        .collect();
    retval.set(v8::Array::new_with_elements(scope, &keys));
}
