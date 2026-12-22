use crate::fetch::{FetchDestination, Initiator};
use cssparser::{
    AtRuleParser, BasicParseErrorKind, CowRcStr, ParseError, Parser, ParserInput, ParserState,
    QualifiedRuleParser, RuleBodyParser, StyleSheetParser, ToCss,
};
use selectors::parser::{ParseRelative, SelectorList};

use super::super::selectors_impl::{AurSelectorParser, AuroraSelectorImpl};
use super::super::{Declaration, Origin, Rule};

// ─── StyleSheetParser integration ────────────────────────────────────────────

/// Parse CSS source into a flat `Vec<Rule>` using cssparser's `StyleSheetParser`.
pub fn parse_rules(
    source: &str,
    fetch_ctx: Option<(&str, &crate::identity::Identity)>,
    origin: Origin,
    source_order: &mut usize,
) -> Vec<Rule> {
    let mut input = ParserInput::new(source);
    let mut parser = Parser::new(&mut input);
    let mut rule_parser = AuroraStyleParser {
        fetch_ctx,
        origin,
        source_order,
    };
    let sheet_parser = StyleSheetParser::new(&mut parser, &mut rule_parser);
    sheet_parser.filter_map(|r| r.ok()).flatten().collect()
}

/// Returns true when the @media condition describes print-only output.
fn is_print_only(condition: &str) -> bool {
    let c = condition.trim().to_ascii_lowercase();
    c == "print"
        || c == "only print"
        || (c.contains("print")
            && !c.contains("screen")
            && !c.contains("all")
            && !c.contains("not print"))
}

// ─── The combined AtRule + QualifiedRule parser ───────────────────────────────

enum AtRulePrelude {
    Media(String),
    Supports,
    Layer,
    Import(String),
}

struct AuroraStyleParser<'a> {
    fetch_ctx: Option<(&'a str, &'a crate::identity::Identity)>,
    origin: Origin,
    source_order: &'a mut usize,
}

impl<'i> AtRuleParser<'i> for AuroraStyleParser<'_> {
    type Prelude = AtRulePrelude;
    type AtRule = Vec<Rule>;
    type Error = ();

    fn parse_prelude<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
    ) -> Result<AtRulePrelude, ParseError<'i, ()>> {
        match name.as_ref().to_ascii_lowercase().as_str() {
            "media" => {
                let condition = collect_prelude_as_string(input);
                Ok(AtRulePrelude::Media(condition))
            }
            "supports" => {
                // Drain the prelude.
                while input.next().is_ok() {}
                Ok(AtRulePrelude::Supports)
            }
            "layer" => {
                while input.next().is_ok() {}
                Ok(AtRulePrelude::Layer)
            }
            "import" => {
                let url = match input.next() {
                    Ok(cssparser::Token::QuotedString(s)) => s.to_string(),
                    Ok(cssparser::Token::UnquotedUrl(s)) => s.to_string(),
                    Ok(cssparser::Token::Function(f)) if f.eq_ignore_ascii_case("url") => input
                        .parse_nested_block(|p| -> Result<String, cssparser::ParseError<'_, ()>> {
                            Ok(p.expect_string_cloned()?.as_ref().to_string())
                        })
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                // Drain the rest of the prelude (media condition after the URL).
                while input.next().is_ok() {}
                Ok(AtRulePrelude::Import(url))
            }
            _ => Err(input.new_error(BasicParseErrorKind::AtRuleInvalid(name))),
        }
    }

    fn rule_without_block(
        &mut self,
        prelude: AtRulePrelude,
        _start: &ParserState,
    ) -> Result<Vec<Rule>, ()> {
        // Only @import ends with `;` (no block).
        if let AtRulePrelude::Import(url) = prelude {
            if url.is_empty() {
                return Ok(vec![]);
            }
            if let Some((base, identity)) = self.fetch_ctx
                && let Ok(resolved) = crate::fetch::resolve_relative_url(base, &url)
                && let Ok(css) = crate::fetch::fetch_string(
                    &resolved,
                    // An imported sheet asks for its own imports.
                    &Initiator::resource(Some(base), FetchDestination::Style),
                    identity,
                )
            {
                let rules = parse_rules(
                    &css,
                    Some((&resolved, identity)),
                    self.origin,
                    self.source_order,
                );
                return Ok(rules);
            }
        }
        Ok(vec![])
    }

    fn parse_block<'t>(
        &mut self,
        prelude: AtRulePrelude,
        _start: &ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<Vec<Rule>, ParseError<'i, ()>> {
        match prelude {
            AtRulePrelude::Media(ref condition) => {
                if is_print_only(condition) {
                    while input.next().is_ok() {}
                    return Ok(vec![]);
                }
                Ok(parse_nested_block(
                    input,
                    self.fetch_ctx,
                    self.origin,
                    self.source_order,
                ))
            }
            AtRulePrelude::Supports | AtRulePrelude::Layer => Ok(parse_nested_block(
                input,
                self.fetch_ctx,
                self.origin,
                self.source_order,
            )),
            _ => {
                while input.next().is_ok() {}
                Ok(vec![])
            }
        }
    }
}

impl<'i> QualifiedRuleParser<'i> for AuroraStyleParser<'_> {
    type Prelude = SelectorList<AuroraSelectorImpl>;
    type QualifiedRule = Vec<Rule>;
    type Error = ();

    fn parse_prelude<'t>(
        &mut self,
        input: &mut Parser<'i, 't>,
    ) -> Result<SelectorList<AuroraSelectorImpl>, ParseError<'i, ()>> {
        SelectorList::parse(&AurSelectorParser, input, ParseRelative::No)
            .map_err(|_| input.new_error(BasicParseErrorKind::QualifiedRuleInvalid))
    }

    fn parse_block<'t>(
        &mut self,
        prelude: SelectorList<AuroraSelectorImpl>,
        _start: &ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<Vec<Rule>, ParseError<'i, ()>> {
        let declarations = parse_declaration_block(input);
        if declarations.is_empty() {
            return Ok(vec![]);
        }

        let rules: Vec<Rule> = prelude
            .slice()
            .iter()
            .map(|selector| {
                let order = *self.source_order;
                *self.source_order += 1;
                Rule {
                    selector: selector.clone(),
                    declarations: declarations.clone(),
                    origin: self.origin,
                    source_order: order,
                }
            })
            .collect();

        Ok(rules)
    }
}

// ─── Declaration parsing ──────────────────────────────────────────────────────

fn parse_declaration_block<'i>(input: &mut Parser<'i, '_>) -> Vec<Declaration> {
    let mut decl_parser = AuroraDeclarationParser;
    RuleBodyParser::new(input, &mut decl_parser)
        .filter_map(Result::ok)
        .collect()
}

struct AuroraDeclarationParser;

impl<'i> cssparser::DeclarationParser<'i> for AuroraDeclarationParser {
    type Declaration = Declaration;
    type Error = ();

    fn parse_value<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
        _state: &ParserState,
    ) -> Result<Declaration, ParseError<'i, ()>> {
        let name = name.to_ascii_lowercase();
        let value_start = input.state();
        while input.next_including_whitespace_and_comments().is_ok() {}
        let raw = input.slice_from(value_start.position());
        let (value, important) = split_important(raw);

        Ok(Declaration {
            name: name.to_string(),
            value,
            important,
        })
    }
}

impl<'i> cssparser::AtRuleParser<'i> for AuroraDeclarationParser {
    type Prelude = ();
    type AtRule = Declaration;
    type Error = ();
}

impl<'i> cssparser::QualifiedRuleParser<'i> for AuroraDeclarationParser {
    type Prelude = ();
    type QualifiedRule = Declaration;
    type Error = ();
}

impl<'i> cssparser::RuleBodyItemParser<'i, Declaration, ()> for AuroraDeclarationParser {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        false
    }
}

fn split_important(value: &str) -> (String, bool) {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(bang_index) = lower.rfind("!important") {
        let suffix = lower[bang_index + "!important".len()..].trim();
        if suffix.is_empty() {
            return (trimmed[..bang_index].trim().to_string(), true);
        }
    }
    (trimmed.to_string(), false)
}

// ─── Helpers for collecting unparsed CSS text ─────────────────────────────────

/// Drain remaining tokens in a prelude parser into a raw string.
fn collect_prelude_as_string<'i>(input: &mut Parser<'i, '_>) -> String {
    let mut s = String::new();
    while let Ok(token) = input.next_including_whitespace_and_comments() {
        s.push_str(&token.to_css_string());
    }
    s
}

/// Parse a CSS block (e.g. @media body) directly as nested rules without string roundtrip.
fn parse_nested_block<'i, 't>(
    input: &mut Parser<'i, 't>,
    fetch_ctx: Option<(&str, &crate::identity::Identity)>,
    origin: Origin,
    source_order: &mut usize,
) -> Vec<Rule> {
    let mut nested = AuroraStyleParser {
        fetch_ctx,
        origin,
        source_order,
    };
    StyleSheetParser::new(input, &mut nested)
        .filter_map(|r| r.ok())
        .flatten()
        .collect()
}

/// Exposed for headless/inline use — parses declarations from a style attribute.
pub(crate) fn parse_declarations_for_style_attribute(source: &str) -> Vec<Declaration> {
    let mut input = ParserInput::new(source);
    let mut parser = Parser::new(&mut input);
    let mut decl_parser = AuroraDeclarationParser;
    RuleBodyParser::new(&mut parser, &mut decl_parser)
        .filter_map(Result::ok)
        .collect()
}
