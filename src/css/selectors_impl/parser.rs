use selectors::parser::{ParseRelative, SelectorList};

use super::{AurNonTSPseudoClass, AurPseudoElement, AuroraSelectorImpl, CssString};

/// Error type for selector parsing — wraps `SelectorParseErrorKind` as opaque.
#[derive(Debug)]
pub struct AurSelectorParseError;

impl<'i> From<selectors::parser::SelectorParseErrorKind<'i>> for AurSelectorParseError {
    fn from(_: selectors::parser::SelectorParseErrorKind<'i>) -> Self {
        AurSelectorParseError
    }
}

// ─── SelectorParser ───────────────────────────────────────────────────────────

/// Implements `selectors::parser::Parser` so we can call `SelectorList::parse`.
pub struct AurSelectorParser;

impl<'i> selectors::parser::Parser<'i> for AurSelectorParser {
    type Impl = AuroraSelectorImpl;
    type Error = AurSelectorParseError;

    fn parse_is_and_where(&self) -> bool {
        true
    }

    fn parse_has(&self) -> bool {
        false
    }

    fn parse_slotted(&self) -> bool {
        true
    }

    fn parse_non_ts_pseudo_class(
        &self,
        _location: cssparser::SourceLocation,
        name: cssparser::CowRcStr<'i>,
    ) -> Result<AurNonTSPseudoClass, cssparser::ParseError<'i, Self::Error>> {
        let pc = match name.as_ref() {
            "link" => AurNonTSPseudoClass::Link,
            "visited" => AurNonTSPseudoClass::Visited,
            "hover" => AurNonTSPseudoClass::Hover,
            "focus" => AurNonTSPseudoClass::Focus,
            "focus-within" => AurNonTSPseudoClass::FocusWithin,
            "active" => AurNonTSPseudoClass::Active,
            "checked" => AurNonTSPseudoClass::Checked,
            "disabled" => AurNonTSPseudoClass::Disabled,
            "enabled" => AurNonTSPseudoClass::Enabled,
            "placeholder" => AurNonTSPseudoClass::Placeholder,
            "defined" => AurNonTSPseudoClass::Defined,
            "host" => AurNonTSPseudoClass::Host,
            _ => AurNonTSPseudoClass::Unknown,
        };
        Ok(pc)
    }

    fn parse_non_ts_functional_pseudo_class<'t>(
        &self,
        name: cssparser::CowRcStr<'i>,
        parser: &mut cssparser::Parser<'i, 't>,
        _after_part: bool,
    ) -> Result<AurNonTSPseudoClass, cssparser::ParseError<'i, Self::Error>> {
        match name.as_ref() {
            "lang" => {
                let lang = parser.expect_ident_or_string()?.to_owned();
                Ok(AurNonTSPseudoClass::Lang(CssString(lang.to_string())))
            }
            "host" => match SelectorList::parse(&AurSelectorParser, parser, ParseRelative::No) {
                Ok(list) => Ok(AurNonTSPseudoClass::HostWith(Box::new(list))),
                Err(_) => {
                    while parser.next().is_ok() {}
                    Ok(AurNonTSPseudoClass::Host)
                }
            },
            _ => {
                // Drain the argument list so the parser stays in sync.
                while parser.next().is_ok() {}
                Ok(AurNonTSPseudoClass::Unknown)
            }
        }
    }

    fn parse_pseudo_element(
        &self,
        location: cssparser::SourceLocation,
        name: cssparser::CowRcStr<'i>,
    ) -> Result<AurPseudoElement, cssparser::ParseError<'i, Self::Error>> {
        let pe = match name.as_ref() {
            "before" => AurPseudoElement::Before,
            "after" => AurPseudoElement::After,
            "placeholder" => AurPseudoElement::Placeholder,
            "selection" => AurPseudoElement::Selection,
            _ => return Err(location.new_custom_error(AurSelectorParseError)),
        };
        Ok(pe)
    }
}

/// Parse a comma-separated selector string into a `SelectorList`.
/// Returns `None` if parsing fails entirely.
#[cfg(any(feature = "v8", test))]
pub fn parse_selector_list(selector_str: &str) -> Option<SelectorList<AuroraSelectorImpl>> {
    let mut input = cssparser::ParserInput::new(selector_str);
    let mut parser = cssparser::Parser::new(&mut input);
    SelectorList::parse(&AurSelectorParser, &mut parser, ParseRelative::No).ok()
}
