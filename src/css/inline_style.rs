use std::collections::BTreeMap;

use cssparser::{CowRcStr, ParseError, Parser, ParserInput, ParserState, RuleBodyParser};

/// The declarations of a style attribute, by property name.
pub fn parse_style_text(css: &str) -> BTreeMap<String, String> {
    let mut input = ParserInput::new(css);
    let mut parser = Parser::new(&mut input);
    RuleBodyParser::new(&mut parser, &mut DeclarationParser)
        .filter_map(Result::ok)
        .collect()
}

struct DeclarationParser;

impl<'i> cssparser::DeclarationParser<'i> for DeclarationParser {
    type Declaration = (String, String);
    type Error = ();

    fn parse_value<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
        _state: &ParserState,
    ) -> Result<Self::Declaration, ParseError<'i, ()>> {
        let value_start = input.state();
        while input.next_including_whitespace_and_comments().is_ok() {}
        let value = without_important(input.slice_from(value_start.position()));
        Ok((name.to_ascii_lowercase(), value.to_string()))
    }
}

impl cssparser::AtRuleParser<'_> for DeclarationParser {
    type Prelude = ();
    type AtRule = (String, String);
    type Error = ();
}

impl cssparser::QualifiedRuleParser<'_> for DeclarationParser {
    type Prelude = ();
    type QualifiedRule = (String, String);
    type Error = ();
}

impl cssparser::RuleBodyItemParser<'_, (String, String), ()> for DeclarationParser {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        false
    }
}

fn without_important(value: &str) -> &str {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    match lower.rfind("!important") {
        Some(bang) if lower[bang + "!important".len()..].trim().is_empty() => value[..bang].trim(),
        _ => value,
    }
}
