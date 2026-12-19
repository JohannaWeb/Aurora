//! Native `CSS` namespace: `CSS.supports()` and `CSS.escape()`.
//!
//! <https://drafts.csswg.org/css-conditional-3/#the-css-namespace> and
//! <https://drafts.csswg.org/cssom/#the-css.escape()-method>. `supports` asks
//! Stylo, the parser that also decides `@supports` rules, so script and
//! stylesheets agree on what Aurora supports.

use std::borrow::Cow;

use style::context::QuirksMode;
use style::parser::ParserContext;
use style::servo_arc::Arc;
use style::stylesheets::supports_rule::{Declaration, SupportsCondition};
use style::stylesheets::{CssRuleType, Origin, UrlExtraData};
use style_traits::ParsingMode;
use stylo_cssparser::Parser;
use v8::MapFnTo;

use super::node_create::v8_str;

/// Runs `f` with a Stylo parser context for declarations in a style rule.
fn with_context<R>(f: impl FnOnce(&mut ParserContext) -> R) -> R {
    let url = url::Url::parse("about:blank").expect("about:blank parses");
    let url_data = UrlExtraData(Arc::new(url));
    let mut context = ParserContext::new(
        Origin::Author,
        &url_data,
        Some(CssRuleType::Style),
        ParsingMode::DEFAULT,
        QuirksMode::NoQuirks,
        Cow::Owned(Default::default()),
        None,
        None,
        Default::default(),
    );
    f(&mut context)
}

/// `CSS.supports(property, value)`: whether `value` parses for `property`.
pub(crate) fn supports_declaration(property: &str, value: &str) -> bool {
    // `!important` is not part of any property's grammar.
    let lower = value.trim_end().to_ascii_lowercase();
    if let Some(bang) = lower.rfind('!')
        && lower[bang + 1..].trim() == "important"
    {
        return false;
    }
    // Stylo reads the name back as one identifier, so it must serialize as
    // one; an empty name has no identifier at all.
    let mut text = String::new();
    if property.is_empty() || stylo_cssparser::serialize_identifier(property, &mut text).is_err() {
        return false;
    }
    text.push_str(": ");
    text.push_str(value);
    with_context(|context| Declaration(text).eval(context))
}

fn eval_condition(text: &str) -> Option<bool> {
    let mut parser = Parser::new(text);
    let condition = parser.parse_entirely(SupportsCondition::parse).ok()?;
    Some(with_context(|context| condition.eval(context)))
}

/// `CSS.supports(conditionText)`: the condition as written, or wrapped in
/// parentheses so a bare declaration like `display: grid` works.
pub(crate) fn supports_condition(text: &str) -> bool {
    eval_condition(text) == Some(true) || eval_condition(&format!("({text})")) == Some(true)
}

/// <https://drafts.csswg.org/cssom/#serialize-an-identifier>
pub(crate) fn escape(ident: &str) -> String {
    let chars: Vec<char> = ident.chars().collect();
    let mut out = String::with_capacity(ident.len());
    for (index, &c) in chars.iter().enumerate() {
        let code = c as u32;
        let code_point_escape = (0x01..=0x1f).contains(&code)
            || code == 0x7f
            || (index == 0 && c.is_ascii_digit())
            || (index == 1 && c.is_ascii_digit() && chars[0] == '-');
        if c == '\0' {
            out.push('\u{FFFD}');
        } else if code_point_escape {
            out.push_str(&format!("\\{code:x} "));
        } else if index == 0 && c == '-' && chars.len() == 1 {
            out.push_str("\\-");
        } else if code >= 0x80 || c == '-' || c == '_' || c.is_ascii_alphanumeric() {
            out.push(c);
        } else {
            out.push('\\');
            out.push(c);
        }
    }
    out
}

fn throw_type_error(scope: &mut v8::PinScope<'_, '_>, method: &str, message: &str) {
    let message = format!("Failed to execute '{method}' on 'CSS': {message}");
    let message = v8_str(scope, &message);
    let error = v8::Exception::type_error(scope, message);
    scope.throw_exception(error);
}

fn arg_string(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments,
    index: i32,
) -> Option<String> {
    let value = args.get(index).to_string(scope)?;
    Some(value.to_rust_string_lossy(scope))
}

fn css_supports(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    let supported = match args.length() {
        0 => {
            return throw_type_error(
                scope,
                "supports",
                "1 argument required, but only 0 present.",
            );
        }
        1 => {
            let Some(text) = arg_string(scope, &args, 0) else {
                return;
            };
            supports_condition(&text)
        }
        _ => {
            let Some(property) = arg_string(scope, &args, 0) else {
                return;
            };
            let Some(value) = arg_string(scope, &args, 1) else {
                return;
            };
            supports_declaration(&property, &value)
        }
    };
    rv.set_bool(supported);
}

fn css_escape(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut rv: v8::ReturnValue,
) {
    if args.length() == 0 {
        return throw_type_error(scope, "escape", "1 argument required, but only 0 present.");
    }
    let Some(ident) = arg_string(scope, &args, 0) else {
        return;
    };
    let escaped = v8_str(scope, &escape(&ident));
    rv.set(escaped.into());
}

/// Installs the `CSS` namespace object on `global`.
pub(super) fn install<'s>(scope: &mut v8::PinScope<'s, '_>, global: v8::Local<'s, v8::Object>) {
    let css = v8::Object::new(scope);
    let operations: [(&str, v8::FunctionCallback); 2] = [
        ("supports", css_supports.map_fn_to()),
        ("escape", css_escape.map_fn_to()),
    ];
    for (name, callback) in operations {
        let function = v8::FunctionTemplate::builder_raw(callback)
            .length(1)
            .constructor_behavior(v8::ConstructorBehavior::Throw)
            .build(scope)
            .get_function(scope)
            .expect("CSS operation");
        let key = v8_str(scope, name);
        function.set_name(key);
        css.set(scope, key.into(), function.into());
    }
    let tag = v8::Symbol::get_to_string_tag(scope);
    let class_name = v8_str(scope, "CSS");
    css.define_own_property(
        scope,
        tag.into(),
        class_name.into(),
        v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
    );
    let key = v8_str(scope, "CSS");
    global.define_own_property(
        scope,
        key.into(),
        css.into(),
        v8::PropertyAttribute::DONT_ENUM,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_declarations_through_stylo() {
        assert!(supports_declaration("color", "red"));
        assert!(supports_declaration("color", "var(--a)"));
        assert!(supports_declaration("--anything", "1px solid"));
        assert!(supports_declaration("display", "grid"));
        assert!(!supports_declaration("color", "not-a-colour"));
        assert!(!supports_declaration("colour", "red"));
        assert!(!supports_declaration("color", "red !important"));
        assert!(!supports_declaration("", "red"));
    }

    #[test]
    fn supports_conditions_with_and_without_parentheses() {
        assert!(supports_condition("(display: flex)"));
        assert!(supports_condition("display: flex"));
        assert!(supports_condition("(display: flex) and (color: red)"));
        assert!(supports_condition("not (display: nope)"));
        assert!(!supports_condition("(display: nope)"));
        assert!(!supports_condition("(display: flex) {} x"));
        assert!(supports_condition("selector(a > b)"));
    }

    #[test]
    fn escape_serializes_identifiers() {
        assert_eq!(escape("a b"), "a\\ b");
        assert_eq!(escape("1a"), "\\31 a");
        assert_eq!(escape("-1"), "-\\31 ");
        assert_eq!(escape("-"), "\\-");
        assert_eq!(escape("a\0b"), "a\u{FFFD}b");
        assert_eq!(escape("\u{7f}"), "\\7f ");
        assert_eq!(escape("é_-x"), "é_-x");
        assert_eq!(escape("#id.cls"), "\\#id\\.cls");
    }
}
