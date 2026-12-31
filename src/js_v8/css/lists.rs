//! `CSSRuleList` and `StyleSheetList`, and what `MediaList` has in common
//! with them: <https://drafts.csswg.org/cssom/#the-stylesheetlist-interface>.

use super::super::location::accessor;
use super::super::navigator::interface::operation;
use super::super::node_create::v8_str;
use super::super::receiver::in_own_window;
use super::super::registry::NodeRegistry;
use super::super::runtime::type_error;
use super::super::templates::{node_handle, throw_illegal_invocation};
use super::{
    Args, Object, Scope, define, elements, get, get_object, media, new_object, place, set, set_text,
};

/// The document or shadow root that a list has the stylesheets of.
const ROOT: &str = "StyleSheetList.root";
/// The list of a document or shadow root.
const LIST: &str = "DocumentOrShadowRoot.styleSheets";
/// The stylesheets that were found in the tree at [`VERSION`].
const FOUND: &str = "StyleSheetList.found";
const VERSION: &str = "StyleSheetList.version";

pub(super) fn install(scope: Scope) {
    for name in ["CSSRuleList", "StyleSheetList"] {
        let shape = |instance: v8::Local<v8::ObjectTemplate>| {
            instance.set_indexed_property_handler(indexed());
        };
        if let Some((_, prototype)) = define(scope, name, None, shape) {
            install_members(scope, prototype);
        }
    }
}

/// Defines `length`, `item()` and the iterator.
pub(super) fn install_members<'s>(scope: Scope<'_, 's, '_>, prototype: Object<'s>) {
    let getter = in_own_window(length);
    accessor(scope, prototype, "length", getter, None, None, true);
    operation(scope, prototype, "item", 1, item, None);
    let global = scope.get_current_context().global(scope);
    let values = ["Array", "prototype", "values"]
        .into_iter()
        .try_fold(global, |object, name| {
            let value = object.get(scope, v8_str(scope, name).into())?;
            v8::Local::<v8::Object>::try_from(value).ok()
        });
    if let Some(values) = values {
        let key = v8::Symbol::get_iterator(scope).into();
        let hidden = v8::PropertyAttribute::DONT_ENUM;
        prototype.define_own_property(scope, key, values.into(), hidden);
    }
}

/// Defines `styleSheets` of a document or shadow root.
pub(super) fn install_on_root<'s>(scope: Scope<'_, 's, '_>, prototype: Object<'s>) {
    let getter = in_own_window(style_sheets);
    accessor(scope, prototype, "styleSheets", getter, None, None, true);
}

fn style_sheets<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let root = args.this();
    if node_handle(scope, root).is_none() {
        return throw_illegal_invocation(scope);
    }
    if let Some(list) = get_object(scope, root, LIST) {
        return rv.set(list.into());
    }
    if let Some(list) = new_object(scope, "StyleSheetList") {
        set(scope, list, ROOT, root.into());
        set(scope, root, LIST, list.into());
        rv.set(list.into());
    }
}

/// The stylesheets of the elements in a tree, in tree order.
fn sheets_of<'s>(
    scope: Scope<'_, 's, '_>,
    list: Object<'s>,
    root: Object<'s>,
) -> Option<v8::Local<'s, v8::Array>> {
    let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
    let root = node_handle(scope, root)?.node;
    let version = registry.render_document().and_then(|document| {
        let sheets = document.try_borrow().ok()?.sheet_generation();
        Some(format!("{} {sheets}", crate::dom::version(false)))
    });
    if let Some(version) = &version
        && let Some(found) = get(scope, list, VERSION)
        && found.to_rust_string_lossy(scope) == *version
    {
        return v8::Local::try_from(get(scope, list, FOUND)?).ok();
    }
    let owners = root
        .subtree()
        .filter(|node| node.is_tag("style") || node.is_tag("link"));
    let mut found = Vec::new();
    for element in owners {
        let element = elements::wrapper(scope, &registry, element);
        if let Some(sheet) = elements::sheet_of(scope, element) {
            found.push(sheet.into());
        }
    }
    let found = v8::Array::new_with_elements(scope, &found);
    if let Some(version) = version {
        set(scope, list, FOUND, found.into());
        set_text(scope, list, VERSION, &version);
    }
    Some(found)
}

/// How many items a list of any kind has; `None` if it is no list.
fn count<'s>(scope: Scope<'_, 's, '_>, list: Object<'s>) -> Option<u32> {
    if get(scope, list, place::PARENT).is_some() {
        return Some(place::length(scope, list));
    }
    if let Some(root) = get_object(scope, list, ROOT) {
        return Some(sheets_of(scope, list, root).map_or(0, |sheets| sheets.length()));
    }
    media::queries(scope, list).map(|queries| queries.len() as u32)
}

fn at<'s>(
    scope: Scope<'_, 's, '_>,
    list: Object<'s>,
    index: u32,
) -> Option<v8::Local<'s, v8::Value>> {
    if get(scope, list, place::PARENT).is_some() {
        return place::rule_at(scope, list, index).map(Into::into);
    }
    if let Some(root) = get_object(scope, list, ROOT) {
        let sheets = sheets_of(scope, list, root)?;
        return (index < sheets.length()).then(|| sheets.get_index(scope, index))?;
    }
    let queries = media::queries(scope, list)?;
    let query = queries.get(index as usize)?;
    Some(v8_str(scope, query).into())
}

fn length<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    match count(scope, args.this()) {
        Some(count) => rv.set_uint32(count),
        None => throw_illegal_invocation(scope),
    }
}

fn item<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    if count(scope, args.this()).is_none() {
        return throw_illegal_invocation(scope);
    }
    if args.length() == 0 {
        let message = "Failed to execute 'item': 1 argument required, but only 0 present.";
        return type_error(scope, message);
    }
    let Some(index) = args.get(0).uint32_value(scope) else {
        return;
    };
    match at(scope, args.this(), index) {
        Some(item) => rv.set(item),
        None => rv.set_null(),
    }
}

/// The items as properties of the list.
pub(super) fn indexed<'s>() -> v8::IndexedPropertyHandlerConfiguration<'s> {
    v8::IndexedPropertyHandlerConfiguration::new()
        .getter(indexed_get)
        .query(indexed_query)
        .enumerator(indexed_keys)
}

fn indexed_get<'s>(
    scope: Scope<'_, 's, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Value>,
) -> v8::Intercepted {
    let Some(item) = at(scope, args.holder(), index) else {
        return v8::Intercepted::kNo;
    };
    rv.set(item);
    v8::Intercepted::kYes
}

fn indexed_query<'s>(
    scope: Scope<'_, 's, '_>,
    index: u32,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Integer>,
) -> v8::Intercepted {
    if count(scope, args.holder()).is_none_or(|count| index >= count) {
        return v8::Intercepted::kNo;
    }
    rv.set_uint32(v8::PropertyAttribute::READ_ONLY.as_u32());
    v8::Intercepted::kYes
}

fn indexed_keys<'s>(
    scope: Scope<'_, 's, '_>,
    args: v8::PropertyCallbackArguments<'s>,
    mut rv: v8::ReturnValue<v8::Array>,
) {
    let count = count(scope, args.holder()).unwrap_or(0);
    let keys: Vec<v8::Local<v8::Value>> = (0..count)
        .map(|index| v8::Integer::new_from_unsigned(scope, index).into())
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &keys));
}
