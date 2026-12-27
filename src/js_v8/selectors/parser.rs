//! Parsing the selectors scripts ask for.

use ::selectors::parser::{ParseRelative, Parser, SelectorList};
use style::selector_parser::{NonTSPseudoClass, PseudoElement, SelectorImpl, SelectorParser};
use style::servo_arc::Arc;
use style::stylesheets::{Namespaces, Origin, UrlExtraData};
use style_traits::{ParseError, StyleParseErrorKind};
use stylo_cssparser::Parser as CssParser;

pub(crate) type Selectors = SelectorList<SelectorImpl>;

/// Stylo's parser with `:has()` and `:nth-child(… of …)`, which stylesheets
/// cannot use yet: Blitz does not know which elements to restyle for them when
/// the page changes. A query looks at the page as it is.
struct ScriptParser<'a>(SelectorParser<'a>);

impl<'i> Parser<'i> for ScriptParser<'_> {
    type Impl = SelectorImpl;
    type Error = StyleParseErrorKind;

    fn parse_has(&self) -> bool {
        true
    }

    fn parse_nth_child_of(&self) -> bool {
        true
    }

    fn parse_slotted(&self) -> bool {
        self.0.parse_slotted()
    }

    fn parse_part(&self) -> bool {
        self.0.parse_part()
    }

    fn parse_is_and_where(&self) -> bool {
        self.0.parse_is_and_where()
    }

    fn parse_parent_selector(&self) -> bool {
        self.0.parse_parent_selector()
    }

    fn parse_host(&self) -> bool {
        self.0.parse_host()
    }

    fn parse_non_ts_pseudo_class(&self, name: &str) -> Result<NonTSPseudoClass, ParseError> {
        self.0.parse_non_ts_pseudo_class(name)
    }

    fn parse_non_ts_functional_pseudo_class(
        &self,
        name: &str,
        arguments: &mut CssParser<'i>,
        after_part: bool,
    ) -> Result<NonTSPseudoClass, ParseError> {
        self.0
            .parse_non_ts_functional_pseudo_class(name, arguments, after_part)
    }

    fn parse_pseudo_element(&self, name: &str) -> Result<PseudoElement, ParseError> {
        self.0.parse_pseudo_element(name)
    }
}

thread_local! {
    // The parser asks whether it reads one of the browser's own stylesheets.
    static NO_URL: UrlExtraData = UrlExtraData(Arc::new(
        url::Url::parse("about:blank").expect("about:blank parses"),
    ));
}

/// Parses a selector list, or `None` when it is invalid (DOM APIs throw a
/// `SyntaxError` for that).
pub(crate) fn parse(selectors: &str) -> Option<Selectors> {
    NO_URL.with(|url_data| {
        let parser = ScriptParser(SelectorParser {
            stylesheet_origin: Origin::Author,
            namespaces: &Namespaces::default(),
            url_data,
            for_supports_rule: false,
        });
        SelectorList::parse(&parser, &mut CssParser::new(selectors), ParseRelative::No).ok()
    })
}
