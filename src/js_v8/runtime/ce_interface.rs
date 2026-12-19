//! Window.customElements and the CustomElementRegistry interface.
use std::cell::RefCell;
use std::rc::Rc;
use v8::MapFnTo;

use crate::js_v8::custom_elements::{CeRegistry, is_valid_custom_element_name};
use crate::js_v8::{bindings, dom_exception, internals, node_create, templates, window_members};

use super::{ctx_registry, custom_elements, v8_str};

struct Registries {
    window: v8::Global<v8::Object>,
    scoped: RefCell<Vec<Rc<CeRegistry>>>,
}

const REGISTRY_ID: &str = "aurora.customElementRegistry";

pub(super) fn install(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>) {
    let class = v8_str(scope, "CustomElementRegistry");
    let template = v8::FunctionTemplate::new(scope, construct);
    template.set_class_name(class);
    template.read_only_prototype();
    let proto = template.prototype_template(scope);
    proto.set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        class.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    for (name, callback, length) in [
        ("define", define.map_fn_to(), 2),
        ("get", get.map_fn_to(), 1),
        ("getName", get_name.map_fn_to(), 1),
        ("whenDefined", when_defined.map_fn_to(), 1),
        ("upgrade", upgrade.map_fn_to(), 1),
        (
            "initialize",
            super::scoped_elements::initialize.map_fn_to(),
            1,
        ),
    ] {
        let operation = bindings::function(scope, callback, name, length);
        proto.set(v8_str(scope, name).into(), operation.into());
    }
    let ctor = template.get_function(scope).expect("registry constructor");
    global.define_own_property(
        scope,
        class.into(),
        ctor.into(),
        v8::PropertyAttribute::DONT_ENUM,
    );
    let window = template
        .instance_template(scope)
        .new_instance(scope)
        .expect("window registry");
    scope.get_current_context().set_slot(Rc::new(Registries {
        window: v8::Global::new(scope, window),
        scoped: RefCell::default(),
    }));
    window_members::readonly(scope, global, "customElements", window_registry);
}

pub(in crate::js_v8) fn type_error(scope: &mut v8::PinScope<'_, '_>, message: &str) {
    let message = v8_str(scope, message);
    let error = v8::Exception::type_error(scope, message);
    scope.throw_exception(error);
}

fn window_registry(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if let Some(slot) = scope.get_current_context().get_slot::<Registries>() {
        retval.set(v8::Local::new(scope, &slot.window).into());
    }
}

fn construct(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    if !args.is_construct_call() {
        return type_error(scope, "CustomElementRegistry requires new");
    }
    let Some(slot) = scope.get_current_context().get_slot::<Registries>() else {
        return;
    };
    let mut scoped = slot.scoped.borrow_mut();
    let id = v8::Integer::new_from_unsigned(scope, scoped.len() as u32);
    let key = node_create::private_key(scope, REGISTRY_ID);
    args.this().set_private(scope, key, id.into());
    scoped.push(Rc::default());
}

pub(super) fn window_instance(scope: &mut v8::PinScope<'_, '_>) -> Option<v8::Global<v8::Object>> {
    Some(
        scope
            .get_current_context()
            .get_slot::<Registries>()?
            .window
            .clone(),
    )
}

pub(super) fn resolve_registry(
    scope: &mut v8::PinScope<'_, '_>,
    this: v8::Local<v8::Object>,
) -> Option<Rc<CeRegistry>> {
    let slot = scope.get_current_context().get_slot::<Registries>()?;
    if this == v8::Local::new(scope, &slot.window) {
        return Some(ctx_registry(scope)?.ce_registry.clone());
    }
    let key = node_create::private_key(scope, REGISTRY_ID);
    if this.get_creation_context(scope) == Some(scope.get_current_context())
        && let Some(id) = this.get_private(scope, key)
        && id.is_uint32()
    {
        return slot
            .scoped
            .borrow()
            .get(id.uint32_value(scope)? as usize)
            .cloned();
    }
    None
}

pub(super) fn registry(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<Rc<CeRegistry>> {
    if let Some(registry) = resolve_registry(scope, args.this()) {
        return Some(registry);
    }
    templates::throw_illegal_invocation(scope);
    None
}

fn define(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(ce) = registry(scope, &args) else {
        return;
    };
    let Some(name) = custom_elements::register(scope, &ce, &args) else {
        return;
    };
    if let Some(owner) = ctx_registry(scope) {
        if Rc::ptr_eq(&owner.ce_registry, &ce) {
            if let Some(hook) = internals::hook(scope, "__aurora_ce_registered__") {
                let name = v8_str(scope, &name);
                hook.call(scope, args.this().into(), &[name.into(), args.get(1)]);
            }
        } else {
            super::scoped_elements::upgrade_defined(scope, &owner, &ce, &name);
        }
    }
}

fn get(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(ce) = registry(scope, &args) else {
        return;
    };
    if args.length() == 0 {
        return type_error(scope, "Expected a custom element name");
    }
    if let Some(name) = args.get(0).to_string(scope)
        && let Some(def) = ce.lookup(&name.to_rust_string_lossy(scope))
    {
        retval.set(v8::Local::new(scope, &def.constructor).into());
    }
}

fn get_name(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(ce) = registry(scope, &args) else {
        return;
    };
    let Ok(ctor) = v8::Local::<v8::Function>::try_from(args.get(0)) else {
        return type_error(scope, "Expected a constructor");
    };
    if let Some(name) = ce.name_for(scope, ctor) {
        retval.set(v8_str(scope, &name).into());
    } else {
        retval.set_null();
    }
}

fn when_defined(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(ce) = registry(scope, &args) else {
        return;
    };
    let Some(name) = args.get(0).to_string(scope) else {
        return;
    };
    let name = name.to_rust_string_lossy(scope);
    if let Some(pending) = ce.pending_definition(&name) {
        let resolver = v8::Local::new(scope, pending);
        retval.set(resolver.get_promise(scope).into());
        return;
    }
    let Some(resolver) = v8::PromiseResolver::new(scope) else {
        return;
    };
    retval.set(resolver.get_promise(scope).into());
    if !is_valid_custom_element_name(&name) {
        if let Some(error) =
            dom_exception::create(scope, "SyntaxError", "Invalid custom element name")
        {
            resolver.reject(scope, error);
        }
    } else if let Some(def) = ce.lookup(&name) {
        let ctor = v8::Local::new(scope, &def.constructor);
        resolver.resolve(scope, ctor.into());
    } else {
        ce.push_when_defined(&name, v8::Global::new(scope, resolver));
    }
}

fn upgrade(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(ce) = registry(scope, &args) else {
        return;
    };
    let Some(owner) = ctx_registry(scope) else {
        return;
    };
    let Some(root) = node_create::node_from_js(scope, args.get(0), &owner) else {
        return type_error(scope, "Expected a Node");
    };
    if Rc::ptr_eq(&owner.ce_registry, &ce) {
        if let Some(hook) = internals::hook(scope, "__aurora_ce_upgrade_tree__") {
            hook.call(scope, args.this().into(), &[args.get(0)]);
        }
    } else {
        super::scoped_elements::upgrade_tree(scope, &owner, &ce, &root);
    }
}
