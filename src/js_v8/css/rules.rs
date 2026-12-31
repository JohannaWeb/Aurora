//! `CSSRule` and the interfaces of each kind of rule:
//! <https://drafts.csswg.org/cssom/#the-cssrule-interface>.

use std::collections::BTreeMap;

use super::super::location::accessor;
use super::super::navigator::interface::operation;
use super::super::node_create::v8_str;
use super::super::receiver::in_own_window;
use super::super::templates::throw_illegal_invocation;
use super::place::{self, Place};
use super::{Args, Object, Scope, define, get, media, text_argument, throw_css_error};

/// The interfaces with what they inherit from and those of their attributes
/// that are plain text. The renderer names the attributes the same.
const INTERFACES: [(&str, &str, &[&str]); 25] = [
    ("CSSRule", "", &[]),
    ("CSSGroupingRule", "CSSRule", &[]),
    ("CSSStyleRule", "CSSGroupingRule", &[]),
    ("CSSConditionRule", "CSSGroupingRule", &["conditionText"]),
    ("CSSMediaRule", "CSSConditionRule", &[]),
    ("CSSSupportsRule", "CSSConditionRule", &[]),
    ("CSSContainerRule", "CSSConditionRule", &[]),
    ("CSSImportRule", "CSSRule", &["href"]),
    ("CSSNamespaceRule", "CSSRule", &["namespaceURI", "prefix"]),
    ("CSSFontFaceRule", "CSSRule", &[]),
    ("CSSPageRule", "CSSGroupingRule", &["selectorText"]),
    ("CSSMarginRule", "CSSRule", &["name"]),
    ("CSSKeyframesRule", "CSSRule", &["name"]),
    ("CSSKeyframeRule", "CSSRule", &["keyText"]),
    ("CSSLayerBlockRule", "CSSGroupingRule", &["name"]),
    ("CSSLayerStatementRule", "CSSRule", &[]),
    (
        "CSSPropertyRule",
        "CSSRule",
        &["name", "syntax", "initialValue"],
    ),
    ("CSSCounterStyleRule", "CSSRule", &["name"]),
    ("CSSFontFeatureValuesRule", "CSSRule", &["fontFamily"]),
    (
        "CSSFontPaletteValuesRule",
        "CSSRule",
        &["name", "fontFamily", "basePalette", "overrideColors"],
    ),
    ("CSSScopeRule", "CSSGroupingRule", &[]),
    ("CSSStartingStyleRule", "CSSGroupingRule", &[]),
    ("CSSNestedDeclarations", "CSSRule", &[]),
    ("CSSPositionTryRule", "CSSRule", &["name"]),
    ("CSSViewTransitionRule", "CSSRule", &[]),
];

/// The interfaces of the rules that have declarations.
const WITH_STYLE: [&str; 7] = [
    "CSSStyleRule",
    "CSSFontFaceRule",
    "CSSPageRule",
    "CSSMarginRule",
    "CSSKeyframeRule",
    "CSSNestedDeclarations",
    "CSSPositionTryRule",
];

/// <https://drafts.csswg.org/cssom/#dom-cssrule-type>
const TYPES: [(&str, i32); 13] = [
    ("STYLE_RULE", 1),
    ("CHARSET_RULE", 2),
    ("IMPORT_RULE", 3),
    ("MEDIA_RULE", 4),
    ("FONT_FACE_RULE", 5),
    ("PAGE_RULE", 6),
    ("KEYFRAMES_RULE", 7),
    ("KEYFRAME_RULE", 8),
    ("MARGIN_RULE", 9),
    ("NAMESPACE_RULE", 10),
    ("COUNTER_STYLE_RULE", 11),
    ("SUPPORTS_RULE", 12),
    ("FONT_FEATURE_VALUES_RULE", 14),
];

pub(super) fn install(scope: Scope) {
    let mut templates = BTreeMap::new();
    for (name, parent, texts) in INTERFACES {
        let parent = templates.get(parent).copied();
        let Some((template, prototype)) = define(scope, name, parent, |_| {}) else {
            continue;
        };
        templates.insert(name, template);
        for text in texts {
            let data = Some(v8_str(scope, text).into());
            let getter = in_own_window(text_attribute);
            accessor(scope, prototype, text, getter, None, data, true);
        }
        if WITH_STYLE.contains(&name) {
            let getter = in_own_window(super::declarations::of_rule);
            let setter = Some(in_own_window(super::declarations::set_of_rule));
            accessor(scope, prototype, "style", getter, setter, None, true);
        }
        install_members(scope, name, prototype);
        if name == "CSSRule" {
            install_types(scope, template, prototype);
        }
    }
}

fn install_members<'s>(scope: Scope<'_, 's, '_>, interface: &str, prototype: Object<'s>) {
    let attribute = |scope: Scope<'_, 's, '_>, name, getter: v8::FunctionCallback| {
        accessor(scope, prototype, name, getter, None, None, true);
    };
    match interface {
        "CSSRule" => {
            let getter = in_own_window(css_text);
            // Rules can't be changed this way, but it isn't an error to try
            let setter = Some(in_own_window(ignore));
            accessor(scope, prototype, "cssText", getter, setter, None, true);
            attribute(scope, "parentRule", in_own_window(parent_rule));
            attribute(scope, "parentStyleSheet", in_own_window(parent_sheet));
            attribute(scope, "type", in_own_window(rule_type));
        }
        "CSSGroupingRule" => {
            attribute(scope, "cssRules", in_own_window(css_rules));
            operation(scope, prototype, "insertRule", 1, insert_rule, None);
            operation(scope, prototype, "deleteRule", 1, delete_rule, None);
        }
        "CSSStyleRule" => {
            let data = Some(v8_str(scope, "selectorText").into());
            let getter = in_own_window(text_attribute);
            let setter = Some(in_own_window(set_selector_text));
            accessor(scope, prototype, "selectorText", getter, setter, data, true);
        }
        "CSSMediaRule" | "CSSImportRule" => media::install_on(scope, prototype),
        "CSSKeyframesRule" => {
            attribute(scope, "cssRules", in_own_window(css_rules));
            attribute(scope, "length", in_own_window(keyframe_count));
            operation(scope, prototype, "appendRule", 1, insert_rule, None);
            operation(scope, prototype, "deleteRule", 1, delete_keyframe, None);
            operation(scope, prototype, "findRule", 1, find_keyframe, None);
        }
        "CSSLayerStatementRule" => attribute(scope, "nameList", in_own_window(layer_names)),
        "CSSPropertyRule" => attribute(scope, "inherits", in_own_window(inherits)),
        _ => {}
    }
}

fn install_types<'s>(
    scope: Scope<'_, 's, '_>,
    template: v8::Local<'s, v8::FunctionTemplate>,
    prototype: Object<'s>,
) {
    let Some(interface) = template.get_function(scope) else {
        return;
    };
    for (name, value) in TYPES {
        let name = v8_str(scope, name).into();
        let value = v8::Integer::new(scope, value).into();
        for object in [interface.into(), prototype] {
            let fixed = v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_DELETE;
            object.define_own_property(scope, name, value, fixed);
        }
    }
}

fn ignore(_: Scope, _: v8::FunctionCallbackArguments, _: v8::ReturnValue) {}

/// Whether `object` is a rule. Those that were deleted still are.
fn is_rule<'s>(scope: Scope<'_, 's, '_>, object: Object<'s>) -> bool {
    get(scope, object, place::RULE).is_some()
}

/// `this` as a rule; throws if it is none.
pub(super) fn receiver<'s>(scope: Scope<'_, 's, '_>, args: &Args<'s>) -> Option<Object<'s>> {
    let rule = args.this();
    if is_rule(scope, rule) {
        return Some(rule);
    }
    throw_illegal_invocation(scope);
    None
}

fn text_of<'s>(scope: Scope<'_, 's, '_>, rule: Object<'s>, attribute: &str) -> String {
    let info = Place::of_rule(scope, rule).and_then(|place| place.info(scope));
    let attributes = info.into_iter().flat_map(|info| info.attributes);
    let mut found = attributes.filter(|(name, _)| *name == attribute);
    found.next().map(|(_, text)| text).unwrap_or_default()
}

fn text_attribute<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let Some(rule) = receiver(scope, &args) else {
        return;
    };
    let name = args.data().to_rust_string_lossy(scope);
    let text = text_of(scope, rule, &name);
    rv.set(v8_str(scope, &text).into());
}

fn css_text<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let Some(rule) = receiver(scope, &args) else {
        return;
    };
    let info = Place::of_rule(scope, rule).and_then(|place| place.info(scope));
    let text = info.map(|info| info.css_text).unwrap_or_default();
    rv.set(v8_str(scope, &text).into());
}

fn rule_type<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let Some(rule) = receiver(scope, &args) else {
        return;
    };
    let info = Place::of_rule(scope, rule).and_then(|place| place.info(scope));
    // Newer kinds of rules have no number of their own
    let number = info.map_or(0, |info| u32::from(info.rule_type));
    let known = TYPES.iter().any(|(_, value)| *value as u32 == number);
    rv.set_uint32(if known { number } else { 0 });
}

fn parent_rule<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let Some(rule) = receiver(scope, &args) else {
        return;
    };
    rv.set_null();
    if let Some(parent) = place::parent_of(scope, rule)
        && is_rule(scope, parent)
    {
        rv.set(parent.into());
    }
}

fn parent_sheet<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let Some(mut parent) = receiver(scope, &args) else {
        return;
    };
    rv.set_null();
    while is_rule(scope, parent) {
        let Some(next) = place::parent_of(scope, parent) else {
            return;
        };
        parent = next;
    }
    rv.set(parent.into());
}

fn css_rules<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    if let Some(rule) = receiver(scope, &args)
        && let Some(list) = place::children(scope, rule)
    {
        rv.set(list.into());
    }
}

fn insert_rule<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, rv: v8::ReturnValue) {
    if let Some(rule) = receiver(scope, &args) {
        insert(scope, rule, &args, rv);
    }
}

/// `insertRule(rule, index)` of a stylesheet or rule.
pub(super) fn insert<'s>(
    scope: Scope<'_, 's, '_>,
    parent: Object<'s>,
    args: &Args<'s>,
    mut rv: v8::ReturnValue,
) {
    let Some(text) = text_argument(scope, args, 0, "'insertRule'") else {
        return;
    };
    let Some(index) = args.get(1).uint32_value(scope) else {
        return;
    };
    match place::insert(scope, parent, &text, index as usize) {
        Ok(index) => rv.set_uint32(index),
        Err(error) => throw_css_error(scope, "'insertRule'", error),
    }
}

fn delete_rule<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    if let Some(rule) = receiver(scope, &args) {
        delete(scope, rule, &args);
    }
}

/// `deleteRule(index)` of a stylesheet or rule.
pub(super) fn delete<'s>(scope: Scope<'_, 's, '_>, parent: Object<'s>, args: &Args<'s>) {
    if text_argument(scope, args, 0, "'deleteRule'").is_none() {
        return;
    }
    let Some(index) = args.get(0).uint32_value(scope) else {
        return;
    };
    if let Err(error) = place::delete(scope, parent, index) {
        throw_css_error(scope, "'deleteRule'", error);
    }
}

fn set_selector_text<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    let Some(rule) = receiver(scope, &args) else {
        return;
    };
    let Some(text) = args.get(0).to_string(scope) else {
        return;
    };
    let text = text.to_rust_string_lossy(scope);
    if let Some(place) = Place::of_rule(scope, rule) {
        // Without effect if it isn't a selector
        let _ = place.change(scope, |document, id, path| {
            document.stylesheet_rule_set_selector_text(id, path, &text)
        });
    }
}

fn keyframe_count<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    if let Some(rule) = receiver(scope, &args)
        && let Some(list) = place::children(scope, rule)
    {
        rv.set_uint32(place::length(scope, list));
    }
}

/// The last keyframe for the selector in the first argument.
fn keyframe_for<'s>(scope: Scope<'_, 's, '_>, args: &Args<'s>) -> Option<(u32, Object<'s>)> {
    let rule = receiver(scope, args)?;
    let selector = text_argument(scope, args, 0, "'findRule'")?;
    let parts = |text: &str| -> Vec<String> {
        let parts = text.split(',').map(|part| part.trim().to_ascii_lowercase());
        parts
            .map(|part| match part.as_str() {
                "from" => "0%".to_owned(),
                "to" => "100%".to_owned(),
                _ => part,
            })
            .collect()
    };
    let wanted = parts(&selector);
    let list = place::children(scope, rule)?;
    (0..place::length(scope, list)).rev().find_map(|index| {
        let keyframe = place::rule_at(scope, list, index)?;
        let text = text_of(scope, keyframe, "keyText");
        (parts(&text) == wanted).then_some((index, keyframe))
    })
}

fn find_keyframe<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    rv.set_null();
    if let Some((_, keyframe)) = keyframe_for(scope, &args) {
        rv.set(keyframe.into());
    }
}

fn delete_keyframe<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    if let Some((index, _)) = keyframe_for(scope, &args) {
        let _ = place::delete(scope, args.this(), index);
    }
}

fn layer_names<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let Some(rule) = receiver(scope, &args) else {
        return;
    };
    let names = text_of(scope, rule, "nameList");
    let names: Vec<v8::Local<v8::Value>> = names
        .split(", ")
        .map(|name| v8_str(scope, name).into())
        .collect();
    let names = v8::Array::new_with_elements(scope, &names);
    names.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    rv.set(names.into());
}

fn inherits<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    if let Some(rule) = receiver(scope, &args) {
        rv.set_bool(text_of(scope, rule, "inherits") == "true");
    }
}

/// Has `new` be the rule at a place instead of the one that is there.
pub(super) fn replace<'s>(
    scope: Scope<'_, 's, '_>,
    place: &Place<'s>,
    new: impl FnOnce(&str) -> Option<String>,
) -> Result<(), blitz_dom::CssomError> {
    use blitz_dom::CssomError::{NotFound, Syntax};
    place.change(scope, |document, id, path| {
        let (index, parent) = path.split_last().ok_or(NotFound)?;
        let old = document.stylesheet_rule_info(id, path).ok_or(NotFound)?;
        let new = new(&old.css_text).ok_or(Syntax)?;
        document.stylesheet_delete_rule(id, parent, *index)?;
        document
            .stylesheet_insert_rule(id, parent, &new, *index)
            .or_else(|_| document.stylesheet_insert_rule(id, parent, &old.css_text, *index))?;
        Ok(())
    })
}
