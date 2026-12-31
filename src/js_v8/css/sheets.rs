//! `StyleSheet` and `CSSStyleSheet`:
//! <https://drafts.csswg.org/cssom/#the-cssstylesheet-interface>.

use std::sync::atomic::{AtomicU64, Ordering};

use blitz_dom::CssomError;

use super::super::dom_exception::throw_dom_exception;
use super::super::location::accessor;
use super::super::navigator::interface::{Failure, operation, settle};
use super::super::node_create::v8_str;
use super::super::receiver::in_own_window;
use super::super::registry::NodeRegistry;
use super::super::runtime::type_error;
use super::super::templates::{node_handle, throw_illegal_invocation};
use super::place::{self, OWNER, Place, SHEET};
use super::{
    Args, Object, Scope, define, finish, get, get_object, media, rules, set, text_argument,
    throw_css_error,
};
use crate::fetch::origin_policy::is_same_origin;

/// Those that script made have it.
const CONSTRUCTED: &str = "CSSStyleSheet.constructed";

pub(super) fn install(scope: Scope) {
    let Some((parent, prototype)) = define(scope, "StyleSheet", None, |_| {}) else {
        return;
    };
    for name in ["type", "href", "ownerNode", "parentStyleSheet", "title"] {
        let data = Some(v8_str(scope, name).into());
        let getter = in_own_window(attribute);
        accessor(scope, prototype, name, getter, None, data, true);
    }
    media::install_on(scope, prototype);
    let getter = in_own_window(disabled);
    let setter = Some(in_own_window(set_disabled));
    accessor(scope, prototype, "disabled", getter, setter, None, true);

    let name = v8_str(scope, "CSSStyleSheet");
    let template = v8::FunctionTemplate::builder(construct).build(scope);
    template.set_class_name(name);
    template.read_only_prototype();
    template.inherit(parent);
    template.prototype_template(scope).set_with_attr(
        v8::Symbol::get_to_string_tag(scope).into(),
        name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    let Some(prototype) = finish(scope, "CSSStyleSheet", template, |_| {}) else {
        return;
    };
    let data = Some(v8_str(scope, "ownerRule").into());
    let getter = in_own_window(attribute);
    accessor(scope, prototype, "ownerRule", getter, None, data, true);
    for name in ["cssRules", "rules"] {
        let getter = in_own_window(css_rules);
        accessor(scope, prototype, name, getter, None, None, true);
    }
    operation(scope, prototype, "insertRule", 1, insert_rule, None);
    operation(scope, prototype, "deleteRule", 1, delete_rule, None);
    operation(scope, prototype, "replace", 1, replace, None);
    operation(scope, prototype, "replaceSync", 1, replace_sync, None);
    operation(scope, prototype, "addRule", 0, add_rule, None);
    operation(scope, prototype, "removeRule", 0, remove_rule, None);
}

fn construct<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    if !args.is_construct_call() {
        let message = "Failed to construct 'CSSStyleSheet': Please use the 'new' operator, \
             this DOM object constructor cannot be called as a function.";
        return type_error(scope, message);
    }
    let mut media = String::new();
    let mut disabled = false;
    if let Ok(options) = v8::Local::<v8::Object>::try_from(args.get(0)) {
        let Some(value) = options.get(scope, v8_str(scope, "media").into()) else {
            return;
        };
        if !value.is_undefined() {
            // A `MediaList` is its text as a string
            let Some(value) = value.to_string(scope) else {
                return;
            };
            media = value.to_rust_string_lossy(scope);
        }
        let Some(value) = options.get(scope, v8_str(scope, "disabled").into()) else {
            return;
        };
        disabled = value.boolean_value(scope);
    }
    let Some(document) = place::document(scope) else {
        return type_error(scope, "Failed to construct 'CSSStyleSheet'");
    };
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut document) = document.try_borrow_mut() {
        document.construct_sheet(id, "", &media);
    }
    let sheet = args.this();
    let number = v8::Number::new(scope, id as f64).into();
    set(scope, sheet, SHEET, number);
    let null = v8::null(scope).into();
    set(scope, sheet, OWNER, null);
    let yes = v8::Boolean::new(scope, true).into();
    set(scope, sheet, CONSTRUCTED, yes);
    if disabled {
        disable(scope, sheet, true);
    }
}

/// The number of a stylesheet that script made in this window.
pub(super) fn constructed(scope: Scope, sheet: v8::Local<v8::Object>) -> Option<u64> {
    get(scope, sheet, CONSTRUCTED)?;
    let window = sheet.get_creation_context(scope)?;
    let number = get(scope, sheet, SHEET)?.number_value(scope)?;
    (window == scope.get_current_context()).then_some(number as u64)
}

/// `this` as a stylesheet; throws if it is none.
fn receiver<'s>(scope: Scope<'_, 's, '_>, args: &Args<'s>) -> Option<Object<'s>> {
    let sheet = args.this();
    if get(scope, sheet, SHEET).is_some() {
        return Some(sheet);
    }
    throw_illegal_invocation(scope);
    None
}

/// The address of the stylesheet of a `<link>`.
fn address(scope: Scope, sheet: v8::Local<v8::Object>) -> Option<url::Url> {
    let owner = get_object(scope, sheet, OWNER)?;
    let link = node_handle(scope, owner)?;
    if !link.node.is_tag("link") {
        return None;
    }
    let href = link.node.attribute("href")?;
    link.registry.base_url().join(&href).ok()
}

/// `this`, if script may see its rules; throws otherwise. Those of other
/// sites could tell something about who is signed in there.
fn readable<'s>(scope: Scope<'_, 's, '_>, args: &Args<'s>, member: &str) -> Option<Object<'s>> {
    let sheet = receiver(scope, args)?;
    let Some(address) = address(scope, sheet) else {
        return Some(sheet);
    };
    let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
    if matches!(address.scheme(), "data" | "blob")
        || is_same_origin(&address, &registry.origin_url())
    {
        return Some(sheet);
    }
    let message = format!("Failed to access {member} on 'CSSStyleSheet': Cannot access rules");
    throw_dom_exception(scope, "SecurityError", &message);
    None
}

fn attribute<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let Some(sheet) = receiver(scope, &args) else {
        return;
    };
    rv.set_null();
    match args.data().to_rust_string_lossy(scope).as_str() {
        "type" => rv.set(v8_str(scope, "text/css").into()),
        "ownerNode" => {
            // This notices if the element has another one
            Place::of_sheet(scope, sheet);
            if let Some(owner) = get_object(scope, sheet, OWNER) {
                rv.set(owner.into());
            }
        }
        "href" => {
            if let Some(address) = address(scope, sheet) {
                rv.set(v8_str(scope, address.as_str()).into());
            }
        }
        "title" => {
            let owner = get_object(scope, sheet, OWNER);
            let title = owner
                .and_then(|owner| node_handle(scope, owner)?.node.attribute("title"))
                .filter(|title| !title.is_empty());
            if let Some(title) = title {
                rv.set(v8_str(scope, &title).into());
            }
        }
        // Stylesheets that others import have no objects yet
        _ => {}
    }
}

fn disabled<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let Some(sheet) = receiver(scope, &args) else {
        return;
    };
    let disabled = Place::of_sheet(scope, sheet).and_then(|place| {
        place.read(scope, |document, id, _| {
            Some(document.stylesheet_disabled(id))
        })
    });
    rv.set_bool(disabled == Some(true));
}

fn set_disabled<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    if let Some(sheet) = receiver(scope, &args) {
        let disabled = args.get(0).boolean_value(scope);
        disable(scope, sheet, disabled);
    }
}

fn disable<'s>(scope: Scope<'_, 's, '_>, sheet: Object<'s>, disabled: bool) {
    if let Some(place) = Place::of_sheet(scope, sheet) {
        let _ = place.change(scope, |document, id, _| {
            document.set_stylesheet_disabled(id, disabled);
            Ok(())
        });
    }
}

fn css_rules<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    if let Some(sheet) = readable(scope, &args, "'cssRules'")
        && let Some(list) = place::children(scope, sheet)
    {
        rv.set(list.into());
    }
}

fn insert_rule<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, rv: v8::ReturnValue) {
    if let Some(sheet) = readable(scope, &args, "'insertRule'") {
        rules::insert(scope, sheet, &args, rv);
    }
}

fn delete_rule<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    if let Some(sheet) = readable(scope, &args, "'deleteRule'") {
        rules::delete(scope, sheet, &args);
    }
}

/// `addRule(selector, declarations, index)`, from before there was a standard:
/// <https://drafts.csswg.org/cssom/#legacy-css-style-sheet-members>
fn add_rule<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let Some(sheet) = readable(scope, &args, "'addRule'") else {
        return;
    };
    let mut parts = ["undefined".to_owned(), "undefined".to_owned()];
    for (index, part) in parts.iter_mut().enumerate() {
        let argument = args.get(index as i32);
        if !argument.is_undefined() {
            let Some(text) = argument.to_string(scope) else {
                return;
            };
            *part = text.to_rust_string_lossy(scope);
        }
    }
    let index = if args.get(2).is_undefined() {
        let list = place::children(scope, sheet);
        list.map(|list| place::length(scope, list))
    } else {
        args.get(2).uint32_value(scope)
    };
    let Some(index) = index else {
        return;
    };
    let [selector, declarations] = parts;
    let rule = format!("{selector} {{ {declarations} }}");
    match place::insert(scope, sheet, &rule, index as usize) {
        Ok(_) => rv.set_int32(-1),
        Err(error) => throw_css_error(scope, "'addRule' on 'CSSStyleSheet'", error),
    }
}

fn remove_rule<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    let Some(sheet) = readable(scope, &args, "'removeRule'") else {
        return;
    };
    let index = args.get(0).uint32_value(scope).unwrap_or(0);
    if let Err(error) = place::delete(scope, sheet, index) {
        throw_css_error(scope, "'removeRule' on 'CSSStyleSheet'", error);
    }
}

const NOT_CONSTRUCTED: &str = "Can't call replace on non-constructed CSSStyleSheets.";

/// Puts the rules in `css` in place of all that a stylesheet has; `None` if
/// script didn't make it.
fn replace_rules<'s>(scope: Scope<'_, 's, '_>, sheet: Object<'s>, css: &str) -> Option<()> {
    constructed(scope, sheet)?;
    let place = Place::of_sheet(scope, sheet)?;
    let replaced = place.change(scope, |document, id, _| {
        let blitz_dom::StylesheetId::Constructed(number) = id else {
            return Err(CssomError::InvalidState);
        };
        let media = document.stylesheet_media(id).unwrap_or_default();
        document.set_constructed_stylesheet(number, css, &media);
        Ok(())
    });
    replaced.ok()?;
    place::reset_children(scope, sheet);
    Some(())
}

fn replace_sync<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    let Some(sheet) = receiver(scope, &args) else {
        return;
    };
    let method = "'replaceSync' on 'CSSStyleSheet'";
    let Some(css) = text_argument(scope, &args, 0, method) else {
        return;
    };
    if replace_rules(scope, sheet, &css).is_none() {
        let message = format!("Failed to execute {method}: {NOT_CONSTRUCTED}");
        throw_dom_exception(scope, "NotAllowedError", &message);
    }
}

fn replace<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, rv: v8::ReturnValue) {
    let method = "'replace' on 'CSSStyleSheet'";
    settle(scope, rv, method, |scope| {
        let sheet = receiver(scope, &args).ok_or(Failure::Thrown)?;
        let css = text_argument(scope, &args, 0, method).ok_or(Failure::Thrown)?;
        replace_rules(scope, sheet, &css)
            .ok_or(Failure::Dom("NotAllowedError", NOT_CONSTRUCTED))?;
        Ok(sheet.into())
    });
}
