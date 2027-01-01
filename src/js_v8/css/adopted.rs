//! `adoptedStyleSheets` of documents and shadow roots:
//! <https://drafts.csswg.org/cssom/#dom-documentorshadowroot-adoptedstylesheets>.
//!
//! It is an observable array: script changes it like any other, and each
//! change shows. That takes a proxy, as only that sees what is written.

use v8::MapFnTo;

use super::super::dom_exception::throw_dom_exception;
use super::super::location::accessor;
use super::super::node_create::v8_str;
use super::super::receiver::in_own_window;
use super::super::runtime::type_error;
use super::super::templates::{node_handle, throw_illegal_invocation};
use super::super::web_url::sequence;
use super::{Args, Object, Scope, get_object, place, set, sheets};

/// The proxy that script gets.
const ADOPTED: &str = "DocumentOrShadowRoot.adoptedStyleSheets";
/// The array behind it.
const SHEETS: &str = "DocumentOrShadowRoot.adopted";
/// The document or shadow root that the array belongs to.
const ROOT: &str = "adoptedStyleSheets.root";

pub(super) fn install_on_root<'s>(scope: Scope<'_, 's, '_>, prototype: Object<'s>) {
    let getter = in_own_window(adopted);
    let setter = Some(in_own_window(set_adopted));
    let name = "adoptedStyleSheets";
    accessor(scope, prototype, name, getter, setter, None, true);
}

/// The proxy of a document or shadow root and the array behind it.
fn arrays<'s>(
    scope: Scope<'_, 's, '_>,
    root: Object<'s>,
) -> Option<(Object<'s>, v8::Local<'s, v8::Array>)> {
    node_handle(scope, root)?;
    if let Some(proxy) = get_object(scope, root, ADOPTED) {
        let sheets = v8::Local::try_from(get_object(scope, root, SHEETS)?).ok()?;
        return Some((proxy, sheets));
    }
    let sheets = v8::Array::new(scope, 0);
    let traps = v8::Object::new(scope);
    let traps_of: [(&str, v8::FunctionCallback); 2] = [
        ("defineProperty", define_property.map_fn_to()),
        ("deleteProperty", delete_property.map_fn_to()),
    ];
    for (name, callback) in traps_of {
        let trap = v8::Function::builder_raw(callback).build(scope)?;
        traps.set(scope, v8_str(scope, name).into(), trap.into());
    }
    let proxy: Object = v8::Proxy::new(scope, sheets.into(), traps)?.into();
    set(scope, sheets.into(), ROOT, root.into());
    set(scope, root, SHEETS, sheets.into());
    set(scope, root, ADOPTED, proxy.into());
    Some((proxy, sheets))
}

fn adopted<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    match arrays(scope, args.this()) {
        Some((proxy, _)) => rv.set(proxy.into()),
        None => throw_illegal_invocation(scope),
    }
}

fn set_adopted<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    let Some((_, sheets)) = arrays(scope, args.this()) else {
        return throw_illegal_invocation(scope);
    };
    let message = "Failed to set the 'adoptedStyleSheets' property";
    let Ok(new) = v8::Local::<v8::Object>::try_from(args.get(0)) else {
        return type_error(scope, &format!("{message}: It has to be an array."));
    };
    let Some(new) = sequence(scope, new, message) else {
        return;
    };
    let Some(new) = new else {
        return type_error(scope, &format!("{message}: It has to be an array."));
    };
    if !new.iter().all(|sheet| can_adopt(scope, *sheet)) {
        return;
    }
    set_length(scope, sheets, 0);
    for (index, sheet) in new.into_iter().enumerate() {
        sheets.set_index(scope, index as u32, sheet);
    }
    apply(scope, sheets);
}

fn set_length(scope: Scope, sheets: v8::Local<v8::Array>, length: u32) {
    let length = v8::Integer::new_from_unsigned(scope, length).into();
    sheets.set(scope, v8_str(scope, "length").into(), length);
}

/// Whether `value` can be in the array; throws if it can't.
fn can_adopt(scope: Scope, value: v8::Local<v8::Value>) -> bool {
    let sheet = v8::Local::<v8::Object>::try_from(value).ok();
    let Some(sheet) = sheet.filter(|sheet| super::get(scope, *sheet, place::SHEET).is_some())
    else {
        type_error(scope, "Failed to convert value to 'CSSStyleSheet'.");
        return false;
    };
    if sheets::constructed(scope, sheet).is_none() {
        let message = "Can't adopt non-constructed stylesheets or those of another document.";
        throw_dom_exception(scope, "NotAllowedError", message);
        return false;
    }
    true
}

/// Has the stylesheets in the array apply to the tree that it belongs to.
fn apply(scope: Scope, sheets: v8::Local<v8::Array>) {
    let Some(root) = get_object(scope, sheets.into(), ROOT) else {
        return;
    };
    let Some(data) = node_handle(scope, root) else {
        return;
    };
    let ids: Vec<u64> = (0..sheets.length())
        .filter_map(|index| {
            let sheet = sheets.get_index(scope, index)?;
            sheets::constructed(scope, v8::Local::try_from(sheet).ok()?)
        })
        .collect();
    data.node.set_adopted_sheets(&ids);
    if data.node.is_document()
        && let Some(document) = data.registry.render_document()
        && let Ok(mut document) = document.try_borrow_mut()
    {
        document.adopt_sheets(&ids);
    }
    place::styles_changed(scope);
}

fn array_index(name: &str) -> Option<u32> {
    let index: u32 = name.parse().ok()?;
    (index != u32::MAX && index.to_string() == name).then_some(index)
}

/// The trap for everything that is written, `length` too.
fn define_property<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    rv.set_bool(false);
    let (Ok(sheets), Ok(key), Ok(descriptor)) = (
        v8::Local::<v8::Array>::try_from(args.get(0)),
        v8::Local::<v8::Name>::try_from(args.get(1)),
        v8::Local::<v8::Object>::try_from(args.get(2)),
    ) else {
        return;
    };
    let name = key.to_rust_string_lossy(scope);
    let Some(value) = descriptor.get(scope, v8_str(scope, "value").into()) else {
        return;
    };
    if key.is_string() && name == "length" {
        // Nothing can be skipped, so it only ever gets shorter
        let length = value.uint32_value(scope).unwrap_or(u32::MAX);
        if length > sheets.length() {
            return;
        }
        if length < sheets.length() {
            set_length(scope, sheets, length);
            apply(scope, sheets);
        }
        return rv.set_bool(true);
    }
    if !key.is_string() || array_index(&name).is_none() {
        let defined = sheets.create_data_property(scope, key, value);
        return rv.set_bool(defined == Some(true));
    }
    let index = array_index(&name).unwrap_or_default();
    if index > sheets.length() || !can_adopt(scope, value) {
        return;
    }
    let old = sheets.get_index(scope, index);
    sheets.set_index(scope, index, value);
    if old != Some(value) {
        apply(scope, sheets);
    }
    rv.set_bool(true);
}

fn delete_property<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    rv.set_bool(false);
    let (Ok(sheets), Ok(key)) = (
        v8::Local::<v8::Array>::try_from(args.get(0)),
        v8::Local::<v8::Name>::try_from(args.get(1)),
    ) else {
        return;
    };
    let index = array_index(&key.to_rust_string_lossy(scope)).filter(|_| key.is_string());
    let Some(index) = index else {
        let deleted = sheets.delete(scope, key.into());
        return rv.set_bool(deleted == Some(true));
    };
    // Only the last one can go, so that there is never a gap
    if index + 1 == sheets.length() {
        set_length(scope, sheets, index);
        apply(scope, sheets);
    }
    rv.set_bool(index >= sheets.length());
}
