mod parser;

use std::collections::HashMap;

use crate::dom::NodePtr;

use super::dom_styles::collect_styles;
use super::selectors_impl::element_matches;
use super::{ElementData, Origin, Rule, Selector, StyleMap};

pub(crate) use parser::parse_declarations_for_style_attribute;
pub(super) use parser::parse_rules;

// ─── Stylesheet ───────────────────────────────────────────────────────────────

pub struct Stylesheet {
    pub rules: Vec<Rule>,
    /// Bucket index: maps "#id", ".class", "tag", or "*" → rule indices.
    index: HashMap<String, Vec<usize>>,
}

impl Stylesheet {
    pub fn merge(&mut self, other: Stylesheet) {
        let offset = self.rules.len();
        self.rules.extend(other.rules);
        for (key, indices) in other.index {
            self.index
                .entry(key)
                .or_default()
                .extend(indices.into_iter().map(|i| i + offset));
        }
    }

    pub fn user_agent_stylesheet() -> Self {
        Self::parse_with_origin(
            "html, body, div, p, section, article, aside, nav, header, footer, main, \
             figure, figcaption, blockquote, form, fieldset, details, summary, dialog { display: block; } \
             h1, h2, h3, h4, h5, h6 { display: block; font-weight: bold; } \
             h1 { font-size: 2em; margin-top: 0.67em; margin-bottom: 0.67em; } \
             h2 { font-size: 1.5em; margin-top: 0.83em; margin-bottom: 0.83em; } \
             h3 { font-size: 1.17em; margin-top: 1em; margin-bottom: 1em; } \
             h4 { font-size: 1em; margin-top: 1.33em; margin-bottom: 1.33em; } \
             h5 { font-size: 0.83em; margin-top: 1.67em; margin-bottom: 1.67em; } \
             h6 { font-size: 0.67em; margin-top: 2.33em; margin-bottom: 2.33em; } \
             ul, ol { display: block; padding-left: 40px; margin-top: 1em; margin-bottom: 1em; } \
             li { display: list-item; } \
             dl { display: block; } \
             dt { display: block; font-weight: bold; } \
             dd { display: block; margin-left: 40px; } \
             pre { display: block; white-space: pre; font-family: monospace; \
                   margin-top: 1em; margin-bottom: 1em; } \
             hr { display: block; margin-top: 0.5em; margin-bottom: 0.5em; } \
             table { display: table; } \
             tr { display: table-row; } \
             td, th { display: table-cell; } \
             thead, tbody, tfoot { display: table-row-group; } \
             col { display: table-column; } \
             colgroup { display: table-column-group; } \
             caption { display: table-caption; } \
             th { font-weight: bold; } \
             head, style, script, link, meta, title, noscript, template { display: none; } \
             a, abbr, acronym, b, bdo, big, br, button, cite, code, dfn, em, i, img, \
             input, kbd, label, map, object, q, s, samp, select, small, span, strong, \
             sub, sup, textarea, time, tt, u, var, video { display: inline; } \
             b, strong { font-weight: bold; } \
             i, em, cite, dfn, var { font-style: italic; } \
             small { font-size: 0.8em; } \
             code, kbd, samp, tt { font-family: monospace; } \
             a { color: #0000ee; text-decoration: underline; } \
             a:visited { color: #551a8b; } \
             :link { color: #0000ee; } \
             sup { vertical-align: super; font-size: 0.75em; } \
             sub { vertical-align: sub; font-size: 0.75em; } \
             img, video { display: inline-block; } \
             input, button, select, textarea { display: inline-block; font-family: inherit; font-size: inherit; } \
             button { cursor: pointer; } \
             textarea { white-space: pre-wrap; } \
             ol { list-style-type: decimal; } \
             ul { list-style-type: disc; } \
             ",
            Origin::UserAgent,
        )
    }

    #[allow(dead_code)]
    pub fn parse(source: &str) -> Self {
        Self::parse_with_origin(source, Origin::Author)
    }

    fn parse_with_origin(source: &str, origin: Origin) -> Self {
        do_parse(source, None, origin)
    }

    pub fn from_dom(
        document: &NodePtr,
        base_url: Option<&str>,
        identity: &crate::identity::Identity,
    ) -> Self {
        let mut source = String::new();
        collect_styles(document, base_url, identity, &mut source);
        let fetch_ctx = base_url.map(|b| (b, identity));
        do_parse(&source, fetch_ctx, Origin::Author)
    }

    pub fn styles_for(
        &self,
        element: &ElementData,
        ancestors: &[ElementData],
        siblings: &[ElementData],
        sibling_index: usize,
    ) -> StyleMap {
        // Collect candidates from buckets.
        let mut seen = vec![false; self.rules.len()];
        let mut candidate_indices: Vec<usize> = Vec::new();

        let mut add = |key: &str| {
            if let Some(bucket) = self.index.get(key) {
                for &i in bucket {
                    if !seen[i] {
                        seen[i] = true;
                        candidate_indices.push(i);
                    }
                }
            }
        };

        if let Some(id) = element.attributes.get("id") {
            add(&format!("#{id}"));
        }
        if let Some(class) = element.attributes.get("class") {
            for cls in class.split_whitespace() {
                add(&format!(".{cls}"));
            }
        }
        add(&element.tag_name.to_ascii_lowercase());
        add("*");

        let mut matching: Vec<&Rule> = candidate_indices
            .into_iter()
            .map(|i| &self.rules[i])
            .filter(|rule| {
                element_matches(&rule.selector, element, ancestors, siblings, sibling_index)
            })
            .collect();

        matching.sort_by_key(|rule| (rule.selector.specificity(), rule.source_order));

        let mut styles = StyleMap::default();
        apply_declarations(&mut styles, matching, self);
        styles
    }
}

fn do_parse(
    source: &str,
    fetch_ctx: Option<(&str, &crate::identity::Identity)>,
    origin: Origin,
) -> Stylesheet {
    let mut source_order = 0usize;
    let rules = parse_rules(source, fetch_ctx, origin, &mut source_order);
    let index = build_index(&rules);
    Stylesheet { rules, index }
}

// ─── apply_declarations ───────────────────────────────────────────────────────

fn apply_declarations(styles: &mut StyleMap, rules: Vec<&Rule>, _stylesheet: &Stylesheet) {
    let mut declarations = Vec::new();
    for rule in rules {
        for (declaration_order, decl) in rule.declarations.iter().enumerate() {
            let origin_rank = if decl.important {
                rule.origin.important_rank()
            } else {
                rule.origin.normal_rank()
            };
            declarations.push((
                decl.important,
                origin_rank,
                rule.selector.specificity(),
                rule.source_order,
                declaration_order,
                decl,
            ));
        }
    }
    declarations.sort_by_key(
        |(important, origin_rank, specificity, source_order, declaration_order, _)| {
            (
                *important,
                *origin_rank,
                *specificity,
                *source_order,
                *declaration_order,
            )
        },
    );
    for (_, _, _, _, _, decl) in declarations {
        styles.0.insert(decl.name.clone(), decl.value.clone());
    }
}

// ─── Bucket index ─────────────────────────────────────────────────────────────

fn build_index(rules: &[Rule]) -> HashMap<String, Vec<usize>> {
    let mut index: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, rule) in rules.iter().enumerate() {
        let key = bucket_key_for(&rule.selector);
        index.entry(key).or_default().push(i);
    }
    index
}

fn bucket_key_for(selector: &Selector) -> String {
    use selectors::parser::Component;
    for component in selector.iter() {
        match component {
            Component::ID(id) => return format!("#{}", id.0),
            Component::Class(cls) => return format!(".{}", cls.0),
            Component::LocalName(ln) => return ln.name.0.to_ascii_lowercase(),
            Component::Combinator(_) => break,
            _ => {}
        }
    }
    "*".to_string()
}
