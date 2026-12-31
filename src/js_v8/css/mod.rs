//! Stylesheets for script: <https://drafts.csswg.org/cssom/>.
//!
//! The rules are the renderer's, and nothing here has a copy of them. A
//! `CSSRule` only knows which list it is in; the place of its rule follows
//! from there (see [`place`]), and what script asks is read from the rule.

mod adopted;
mod declarations;
mod elements;
mod lists;
mod media;
mod place;
mod rules;
mod sheets;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use blitz_dom::CssomError;

use super::dom_exception::throw_dom_exception;
use super::location::interface_template;
use super::navigator::interface::expose;
use super::node_create::{private_key, v8_str};
use super::registry::NodeRegistry;

type Scope<'a, 's, 'i> = &'a mut v8::PinScope<'s, 'i>;
type Args<'s> = v8::FunctionCallbackArguments<'s>;
type Object<'s> = v8::Local<'s, v8::Object>;

/// What the objects of each interface are made from.
#[derive(Default)]
struct Templates(RefCell<BTreeMap<&'static str, v8::Global<v8::ObjectTemplate>>>);

pub(super) fn install(scope: Scope, registry: &NodeRegistry) {
    let context = scope.get_current_context();
    context.set_slot(Rc::new(Templates::default()));
    lists::install(scope);
    media::install(scope);
    rules::install(scope);
    declarations::install(scope);
    sheets::install(scope);
    for interface in ["HTMLStyleElement", "HTMLLinkElement"] {
        if let Some(prototype) = prototype_of(scope, registry, interface) {
            elements::install_on(scope, prototype);
        }
    }
    for interface in ["Document", "ShadowRoot"] {
        if let Some(prototype) = prototype_of(scope, registry, interface) {
            lists::install_on_root(scope, prototype);
            adopted::install_on_root(scope, prototype);
        }
    }
}

fn prototype_of<'s>(
    scope: Scope<'_, 's, '_>,
    registry: &NodeRegistry,
    interface: &str,
) -> Option<Object<'s>> {
    let prototypes = registry.interface_prototypes.borrow();
    let prototype = prototypes.get(interface)?;
    Some(v8::Local::new(scope, prototype))
}

/// Defines the interface `name`, which only the browser makes objects of, and
/// returns its prototype.
fn define<'s>(
    scope: Scope<'_, 's, '_>,
    name: &'static str,
    parent: Option<v8::Local<'s, v8::FunctionTemplate>>,
    shape: impl FnOnce(v8::Local<'s, v8::ObjectTemplate>),
) -> Option<(v8::Local<'s, v8::FunctionTemplate>, Object<'s>)> {
    let template = interface_template(scope, name);
    if let Some(parent) = parent {
        template.inherit(parent);
    }
    let prototype = finish(scope, name, template, shape)?;
    Some((template, prototype))
}

/// Puts the interface object of `template` on the window.
fn finish<'s>(
    scope: Scope<'_, 's, '_>,
    name: &'static str,
    template: v8::Local<'s, v8::FunctionTemplate>,
    shape: impl FnOnce(v8::Local<'s, v8::ObjectTemplate>),
) -> Option<Object<'s>> {
    let instance = template.instance_template(scope);
    // Objects with a field can't be cloned
    instance.set_internal_field_count(1);
    shape(instance);
    let context = scope.get_current_context();
    if let Some(templates) = context.get_slot::<Templates>() {
        let instance = v8::Global::new(scope, instance);
        templates.0.borrow_mut().insert(name, instance);
    }
    let global = context.global(scope);
    expose(scope, global, template, name)
}

/// A new object of an interface that was [defined](define) here.
fn new_object<'s>(scope: Scope<'_, 's, '_>, interface: &str) -> Option<Object<'s>> {
    let templates = scope.get_current_context().get_slot::<Templates>()?;
    let template = v8::Local::new(scope, templates.0.borrow().get(interface)?);
    template.new_instance(scope)
}

/// What `object` keeps under `key`, where script can't see it.
fn get<'s>(
    scope: Scope<'_, 's, '_>,
    object: v8::Local<v8::Object>,
    key: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let key = private_key(scope, key);
    let value = object.get_private(scope, key)?;
    (!value.is_undefined()).then_some(value)
}

fn get_object<'s>(
    scope: Scope<'_, 's, '_>,
    object: v8::Local<v8::Object>,
    key: &str,
) -> Option<Object<'s>> {
    v8::Local::try_from(get(scope, object, key)?).ok()
}

fn set(scope: Scope, object: v8::Local<v8::Object>, key: &str, value: v8::Local<v8::Value>) {
    let key = private_key(scope, key);
    object.set_private(scope, key, value);
}

fn set_text(scope: Scope, object: v8::Local<v8::Object>, key: &str, text: &str) {
    let text = v8_str(scope, text).into();
    set(scope, object, key, text);
}

fn forget(scope: Scope, object: v8::Local<v8::Object>, key: &str) {
    let key = private_key(scope, key);
    object.delete_private(scope, key);
}

/// The argument `index` of `method` as a string; throws if it is missing.
fn text_argument(scope: Scope, args: &Args, index: i32, method: &str) -> Option<String> {
    if args.length() <= index {
        let message = format!(
            "Failed to execute {method}: {} argument{} required, but only {} present.",
            index + 1,
            if index == 0 { "" } else { "s" },
            args.length(),
        );
        super::runtime::type_error(scope, &message);
        return None;
    }
    let text = args.get(index).to_string(scope)?;
    Some(text.to_rust_string_lossy(scope))
}

fn throw_css_error(scope: Scope, action: &str, error: CssomError) {
    let reason = match error {
        CssomError::Syntax => "The text isn't a rule that can be there.",
        CssomError::IndexSize => "There is no such place in the list of rules.",
        CssomError::HierarchyRequest => "The rule can't go in that place.",
        CssomError::InvalidState => "The rules can't be changed that way now.",
        CssomError::NotFound | CssomError::NotSupported => "The rules can't be changed.",
    };
    let message = format!("Failed to execute {action}: {reason}");
    throw_dom_exception(scope, error.dom_exception_name(), &message);
}
