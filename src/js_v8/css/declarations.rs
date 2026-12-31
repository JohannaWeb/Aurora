//! `CSSStyleDeclaration` of a rule (`rule.style`):
//! <https://drafts.csswg.org/cssom/#the-cssstyledeclaration-interface>.

use std::rc::Rc;

use blitz_dom::{BaseDocument, CssomError};

use super::super::location::{accessor, interface_template};
use super::super::navigator::interface::operation;
use super::super::node_create::v8_str;
use super::super::receiver::in_own_window;
use super::super::style_class::exposed_css_property;
use super::super::templates::throw_illegal_invocation;
use super::place::Place;
use super::{Args, Object, Scope, get_object, rules, set, text_argument};

/// The rule that the declarations are of.
const RULE: &str = "CSSStyleDeclaration.rule";
/// The declarations of a rule.
const STYLE: &str = "CSSRule.style";

/// What the declarations of rules are made from.
struct Template {
    instance: v8::Global<v8::ObjectTemplate>,
    prototype: v8::Global<v8::Object>,
}

pub(super) fn install(scope: Scope) {
    // The interface object on the window is still the one of `element.style`
    let template = interface_template(scope, "CSSStyleDeclaration");
    let instance = template.instance_template(scope);
    instance.set_internal_field_count(1);
    instance.set_named_property_handler(
        v8::NamedPropertyHandlerConfiguration::new()
            .getter(named_get)
            .setter(named_set)
            .query(named_query)
            .flags(
                v8::PropertyHandlerFlags::NON_MASKING
                    | v8::PropertyHandlerFlags::ONLY_INTERCEPT_STRINGS,
            ),
    );
    instance.set_indexed_property_handler(
        v8::IndexedPropertyHandlerConfiguration::new().getter(indexed_get),
    );
    let prototype = template
        .get_function(scope)
        .and_then(|interface| interface.get(scope, v8_str(scope, "prototype").into()))
        .and_then(|prototype| v8::Local::<v8::Object>::try_from(prototype).ok());
    let Some(prototype) = prototype else {
        return;
    };
    let getter = in_own_window(css_text);
    let setter = Some(in_own_window(set_css_text));
    accessor(scope, prototype, "cssText", getter, setter, None, true);
    let getter = in_own_window(length);
    accessor(scope, prototype, "length", getter, None, None, true);
    let getter = in_own_window(parent_rule);
    accessor(scope, prototype, "parentRule", getter, None, None, true);
    operation(scope, prototype, "item", 1, item, None);
    operation(scope, prototype, "getPropertyValue", 1, value, None);
    operation(scope, prototype, "getPropertyPriority", 1, priority, None);
    operation(scope, prototype, "setProperty", 2, set_property, None);
    operation(scope, prototype, "removeProperty", 1, remove, None);
    let template = Template {
        instance: v8::Global::new(scope, instance),
        prototype: v8::Global::new(scope, prototype),
    };
    scope.get_current_context().set_slot(Rc::new(template));
}

/// The `style` of a rule, the same object each time.
fn style_of<'s>(scope: Scope<'_, 's, '_>, rule: Object<'s>) -> Option<Object<'s>> {
    if let Some(style) = get_object(scope, rule, STYLE) {
        return Some(style);
    }
    let context = scope.get_current_context();
    let template = context.get_slot::<Template>()?;
    let style = v8::Local::new(scope, &template.instance).new_instance(scope)?;
    set(scope, style, RULE, rule.into());
    set(scope, rule, STYLE, style.into());
    // For `style instanceof CSSStyleDeclaration`
    let prototype = v8::Local::new(scope, &template.prototype);
    let interface = v8_str(scope, "CSSStyleDeclaration").into();
    let interface = context.global(scope).get(scope, interface)?;
    if let Ok(interface) = v8::Local::<v8::Object>::try_from(interface)
        && let Some(parent) = interface.get(scope, v8_str(scope, "prototype").into())
        && parent.is_object()
    {
        prototype.set_prototype(scope, parent);
    }
    Some(style)
}

pub(super) fn of_rule<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    if let Some(rule) = rules::receiver(scope, &args)
        && let Some(style) = style_of(scope, rule)
    {
        rv.set(style.into());
    }
}

/// `[PutForwards=cssText]`
pub(super) fn set_of_rule<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    if let Some(rule) = rules::receiver(scope, &args)
        && let Some(text) = args.get(0).to_string(scope)
    {
        let text = text.to_rust_string_lossy(scope);
        write_text(scope, rule, &text);
    }
}

fn write_text<'s>(scope: Scope<'_, 's, '_>, rule: Object<'s>, text: &str) {
    change(scope, rule, |document, id, path| {
        document.stylesheet_rule_style_set_css_text(id, path, text)
    });
}

/// Changes the declarations. What can't be parsed is ignored.
fn change<'s, R>(
    scope: Scope<'_, 's, '_>,
    rule: Object<'s>,
    change: impl FnOnce(&mut BaseDocument, blitz_dom::StylesheetId, &[usize]) -> Result<R, CssomError>,
) -> Option<R> {
    Place::of_rule(scope, rule)?.change(scope, change).ok()
}

/// The rule that `this` has the declarations of; throws if it has none.
fn receiver<'s>(scope: Scope<'_, 's, '_>, args: &Args<'s>) -> Option<Object<'s>> {
    let rule = get_object(scope, args.this(), RULE);
    if rule.is_none() {
        throw_illegal_invocation(scope);
    }
    rule
}

fn names<'s>(scope: Scope<'_, 's, '_>, rule: Object<'s>) -> Vec<String> {
    let names = Place::of_rule(scope, rule)
        .and_then(|place| place.read(scope, BaseDocument::stylesheet_rule_style_property_names));
    names.unwrap_or_default()
}

/// The value of a property and whether it is `!important`.
fn property<'s>(scope: Scope<'_, 's, '_>, rule: Object<'s>, name: &str) -> (String, bool) {
    let found = Place::of_rule(scope, rule).and_then(|place| {
        place.read(scope, |document, id, path| {
            document.stylesheet_rule_style_get_property(id, path, name)
        })
    });
    found.unwrap_or_default()
}

/// Property names are in lower case, unless they are custom.
fn property_name(name: String) -> String {
    if name.starts_with("--") {
        name
    } else {
        name.to_ascii_lowercase()
    }
}

fn css_text<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let Some(rule) = receiver(scope, &args) else {
        return;
    };
    let text = Place::of_rule(scope, rule)
        .and_then(|place| place.read(scope, BaseDocument::stylesheet_rule_style_css_text));
    rv.set(v8_str(scope, &text.unwrap_or_default()).into());
}

fn set_css_text<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    if let Some(rule) = receiver(scope, &args)
        && let Some(text) = args.get(0).to_string(scope)
    {
        let text = text.to_rust_string_lossy(scope);
        write_text(scope, rule, &text);
    }
}

fn length<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    if let Some(rule) = receiver(scope, &args) {
        rv.set_uint32(names(scope, rule).len() as u32);
    }
}

fn parent_rule<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    if let Some(rule) = receiver(scope, &args) {
        rv.set(rule.into());
    }
}

fn item<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let Some(rule) = receiver(scope, &args) else {
        return;
    };
    let Some(index) = args.get(0).uint32_value(scope) else {
        return;
    };
    let names = names(scope, rule);
    let name = names.get(index as usize).map_or("", String::as_str);
    rv.set(v8_str(scope, name).into());
}

fn value<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let method = "'getPropertyValue' on 'CSSStyleDeclaration'";
    if let Some(rule) = receiver(scope, &args)
        && let Some(name) = text_argument(scope, &args, 0, method)
    {
        let (value, _) = property(scope, rule, &property_name(name));
        rv.set(v8_str(scope, &value).into());
    }
}

fn priority<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let method = "'getPropertyPriority' on 'CSSStyleDeclaration'";
    if let Some(rule) = receiver(scope, &args)
        && let Some(name) = text_argument(scope, &args, 0, method)
    {
        let (_, important) = property(scope, rule, &property_name(name));
        rv.set(v8_str(scope, if important { "important" } else { "" }).into());
    }
}

fn set_property<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    let method = "'setProperty' on 'CSSStyleDeclaration'";
    let Some(rule) = receiver(scope, &args) else {
        return;
    };
    let Some(name) = text_argument(scope, &args, 0, method) else {
        return;
    };
    let Some(value) = text_argument(scope, &args, 1, method) else {
        return;
    };
    // [LegacyNullToEmptyString]
    let value = if args.get(1).is_null() { "" } else { &value };
    let priority = args.get(2);
    let priority = if priority.is_null_or_undefined() {
        String::new()
    } else {
        priority.to_rust_string_lossy(scope)
    };
    let important = priority.eq_ignore_ascii_case("important");
    if important || priority.is_empty() {
        write(scope, rule, &property_name(name), value, important);
    }
}

fn write<'s>(scope: Scope<'_, 's, '_>, rule: Object<'s>, name: &str, value: &str, important: bool) {
    change(scope, rule, |document, id, path| {
        document.stylesheet_rule_style_set_property(id, path, name, value, important)
    });
}

fn remove<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let method = "'removeProperty' on 'CSSStyleDeclaration'";
    let Some(rule) = receiver(scope, &args) else {
        return;
    };
    let Some(name) = text_argument(scope, &args, 0, method) else {
        return;
    };
    let name = property_name(name);
    let old = change(scope, rule, |document, id, path| {
        document.stylesheet_rule_style_remove_property(id, path, &name)
    });
    rv.set(v8_str(scope, &old.unwrap_or_default()).into());
}

/// The rule and the CSS name of the property that script calls `name`.
fn named<'s>(
    scope: Scope<'_, 's, '_>,
    name: v8::Local<v8::Name>,
    args: &v8::PropertyCallbackArguments<'s>,
) -> Option<(Object<'s>, String)> {
    let name = exposed_css_property(&name.to_rust_string_lossy(scope))?;
    Some((get_object(scope, args.holder(), RULE)?, name))
}

fn named_get<'s>(
    scope: Scope<'_, 's, '_>,
    name: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some((rule, name)) = named(scope, name, &args) else {
        return v8::Intercepted::kNo;
    };
    let (value, _) = property(scope, rule, &name);
    rv.set(v8_str(scope, &value).into());
    v8::Intercepted::kYes
}

fn named_set<'s>(
    scope: Scope<'_, 's, '_>,
    name: v8::Local<'s, v8::Name>,
    value: v8::Local<'s, v8::Value>,
    args: v8::PropertyCallbackArguments<'s>,
    _: v8::ReturnValue<()>,
) -> v8::Intercepted {
    let Some((rule, name)) = named(scope, name, &args) else {
        return v8::Intercepted::kNo;
    };
    let value = if value.is_null() {
        String::new()
    } else {
        value.to_rust_string_lossy(scope)
    };
    write(scope, rule, &name, &value, false);
    v8::Intercepted::kYes
}

fn named_query<'s>(
    scope: Scope<'_, 's, '_>,
    name: v8::Local<'s, v8::Name>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    if named(scope, name, &args).is_none() {
        return v8::Intercepted::kNo;
    }
    rv.set_uint32(0);
    v8::Intercepted::kYes
}

fn indexed_get<'s>(
    scope: Scope<'_, 's, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(rule) = get_object(scope, args.holder(), RULE) else {
        return v8::Intercepted::kNo;
    };
    let names = names(scope, rule);
    let Some(name) = names.get(index as usize) else {
        return v8::Intercepted::kNo;
    };
    rv.set(v8_str(scope, name).into());
    v8::Intercepted::kYes
}
