//! `CSSRule` and `CSSStyleRule`
//! <https://drafts.csswg.org/cssom/#the-cssrule-interface>, for scripts that
//! ask what a rule is. The rules themselves are still made in script.

use super::location::interface_template;
use super::navigator::interface::expose;

pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    let global = scope.get_current_context().global(scope);
    let rule = interface_template(scope, "CSSRule");
    let style_rule = interface_template(scope, "CSSStyleRule");
    style_rule.inherit(rule);
    expose(scope, global, rule, "CSSRule");
    expose(scope, global, style_rule, "CSSStyleRule");
}
