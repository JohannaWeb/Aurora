use selectors::OpaqueElement;
use selectors::attr::{
    AttrSelectorOperation, AttrSelectorOperator, CaseSensitivity, NamespaceConstraint,
};
use selectors::bloom::BloomFilter;
use selectors::context::{
    MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode,
    SelectorCaches,
};
use selectors::matching::{ElementSelectorFlags, matches_selector};

use super::super::ElementData;
use super::{AurNonTSPseudoClass, AurPseudoElement, AuroraSelectorImpl, CssString, fnv1a};

// ─── CascadeElement ───────────────────────────────────────────────────────────

/// Wraps `ElementData` + tree context so `selectors::Element` can be implemented.
///
/// The `ancestors` slice holds outermost→immediate-parent `ElementData`.
/// The `siblings` slice holds all element siblings at this level.
/// `sibling_index` is the 0-based position of this element among `siblings`.
#[derive(Clone, Debug)]
pub struct CascadeElement<'a> {
    pub element: &'a ElementData,
    pub ancestors: &'a [ElementData],
    pub siblings: &'a [ElementData],
    pub sibling_index: usize,
}

impl<'a> CascadeElement<'a> {
    #[allow(dead_code)]
    pub fn new(
        element: &'a ElementData,
        ancestors: &'a [ElementData],
        siblings: &'a [ElementData],
        sibling_index: usize,
    ) -> Self {
        Self {
            element,
            ancestors,
            siblings,
            sibling_index,
        }
    }
}

impl<'a> selectors::Element for CascadeElement<'a> {
    type Impl = AuroraSelectorImpl;

    fn opaque(&self) -> OpaqueElement {
        OpaqueElement::new(self.element)
    }

    fn parent_element(&self) -> Option<Self> {
        if self.ancestors.is_empty() {
            return None;
        }
        let i = self.ancestors.len() - 1;
        Some(CascadeElement {
            element: &self.ancestors[i],
            ancestors: &self.ancestors[..i],
            siblings: &[], // parent's siblings not tracked
            sibling_index: 0,
        })
    }

    fn parent_node_is_shadow_root(&self) -> bool {
        false
    }

    fn containing_shadow_host(&self) -> Option<Self> {
        None
    }

    fn is_pseudo_element(&self) -> bool {
        false
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        if self.sibling_index == 0 {
            return None;
        }
        let i = self.sibling_index - 1;
        Some(CascadeElement {
            element: &self.siblings[i],
            ancestors: self.ancestors,
            siblings: self.siblings,
            sibling_index: i,
        })
    }

    fn next_sibling_element(&self) -> Option<Self> {
        let next = self.sibling_index + 1;
        if next >= self.siblings.len() {
            return None;
        }
        Some(CascadeElement {
            element: &self.siblings[next],
            ancestors: self.ancestors,
            siblings: self.siblings,
            sibling_index: next,
        })
    }

    fn first_element_child(&self) -> Option<Self> {
        None // children not available in cascade context
    }

    fn is_html_element_in_html_document(&self) -> bool {
        true
    }

    fn has_local_name(&self, local_name: &str) -> bool {
        self.element.tag_name.eq_ignore_ascii_case(local_name)
    }

    fn has_namespace(&self, ns: &str) -> bool {
        ns.is_empty() // HTML elements are in the empty/HTML namespace
    }

    fn is_same_type(&self, other: &Self) -> bool {
        self.element
            .tag_name
            .eq_ignore_ascii_case(&other.element.tag_name)
    }

    fn attr_matches(
        &self,
        ns: &NamespaceConstraint<&CssString>,
        local_name: &CssString,
        operation: &AttrSelectorOperation<&CssString>,
    ) -> bool {
        let name = local_name.0.to_ascii_lowercase();
        let attributes = &self.element.attributes;
        match ns {
            // `[attr]`, and as Aurora declares no `@namespace`, `[|attr]`.
            NamespaceConstraint::Specific(ns) => {
                ns.0.is_empty()
                    && attributes
                        .get(&name)
                        .is_some_and(|value| attribute_value_matches(value, operation))
            }
            // `[*|attr]`
            NamespaceConstraint::Any => attributes.as_slice().iter().any(|attribute| {
                attribute.local_name() == name
                    && attribute_value_matches(attribute.value(), operation)
            }),
        }
    }

    fn match_non_ts_pseudo_class(
        &self,
        pc: &AurNonTSPseudoClass,
        _context: &mut MatchingContext<AuroraSelectorImpl>,
    ) -> bool {
        match pc {
            AurNonTSPseudoClass::Defined => {
                !self.element.tag_name.contains('-') || self.element.custom_element_defined
            }
            AurNonTSPseudoClass::Link => {
                self.element.tag_name.eq_ignore_ascii_case("a")
                    && self.element.attributes.contains_key("href")
            }
            AurNonTSPseudoClass::Lang(lang) => {
                let target = lang.0.to_ascii_lowercase();
                // Check element's own lang attr, then walk ancestors.
                if let Some(el_lang) = self.element.attributes.get("lang") {
                    let el_lang = el_lang.to_ascii_lowercase();
                    return el_lang == target || el_lang.starts_with(&format!("{target}-"));
                }
                for anc in self.ancestors.iter().rev() {
                    if let Some(al) = anc.attributes.get("lang") {
                        let al = al.to_ascii_lowercase();
                        return al == target || al.starts_with(&format!("{target}-"));
                    }
                }
                false
            }
            AurNonTSPseudoClass::Host => self.element.tag_name.contains('-'),
            AurNonTSPseudoClass::HostWith(selector_list) => {
                if !self.element.tag_name.contains('-') {
                    return false;
                }
                selector_list.slice().iter().any(|sel| {
                    element_matches(
                        sel,
                        self.element,
                        self.ancestors,
                        self.siblings,
                        self.sibling_index,
                    )
                })
            }
            // All other state pseudo-classes need runtime interaction tracking.
            _ => false,
        }
    }

    fn match_pseudo_element(
        &self,
        _pe: &AurPseudoElement,
        _context: &mut MatchingContext<AuroraSelectorImpl>,
    ) -> bool {
        false
    }

    fn apply_selector_flags(&self, _flags: ElementSelectorFlags) {}

    fn add_element_unique_hashes(&self, filter: &mut BloomFilter) -> bool {
        filter.insert_hash(fnv1a(&self.element.tag_name));
        if let Some(id) = self.element.attributes.get("id") {
            filter.insert_hash(fnv1a(id));
        }
        true
    }

    fn is_link(&self) -> bool {
        self.element.tag_name.eq_ignore_ascii_case("a")
            && self.element.attributes.contains_key("href")
    }

    fn is_html_slot_element(&self) -> bool {
        false
    }

    fn has_id(&self, id: &CssString, case_sensitivity: CaseSensitivity) -> bool {
        match self.element.attributes.get("id") {
            None => false,
            Some(val) => match case_sensitivity {
                CaseSensitivity::CaseSensitive => val == &id.0,
                CaseSensitivity::AsciiCaseInsensitive => val.eq_ignore_ascii_case(&id.0),
            },
        }
    }

    fn has_class(&self, name: &CssString, case_sensitivity: CaseSensitivity) -> bool {
        let class_attr = self
            .element
            .attributes
            .get("class")
            .map(String::as_str)
            .unwrap_or("");
        class_attr
            .split_whitespace()
            .any(|cls| match case_sensitivity {
                CaseSensitivity::CaseSensitive => cls == name.0,
                CaseSensitivity::AsciiCaseInsensitive => cls.eq_ignore_ascii_case(&name.0),
            })
    }

    fn has_custom_state(&self, _name: &CssString) -> bool {
        false
    }

    fn imported_part(&self, _name: &CssString) -> Option<CssString> {
        None
    }

    fn is_part(&self, _name: &CssString) -> bool {
        false
    }

    fn is_empty(&self) -> bool {
        false // DOM children not available here
    }

    fn is_root(&self) -> bool {
        self.ancestors.is_empty()
    }
}

// ─── Public matching helper ───────────────────────────────────────────────────

/// Match a single `selectors::Selector` against a `CascadeElement`.
pub fn element_matches(
    selector: &selectors::parser::Selector<AuroraSelectorImpl>,
    element: &ElementData,
    ancestors: &[ElementData],
    siblings: &[ElementData],
    sibling_index: usize,
) -> bool {
    let el = CascadeElement {
        element,
        ancestors,
        siblings,
        sibling_index,
    };
    let mut caches = SelectorCaches::default();
    let mut ctx = MatchingContext::new(
        MatchingMode::Normal,
        None,
        &mut caches,
        QuirksMode::NoQuirks,
        NeedsSelectorFlags::No,
        MatchingForInvalidation::No,
    );
    matches_selector(selector, 0, None, &el, &mut ctx)
}

fn attribute_value_matches(actual: &str, operation: &AttrSelectorOperation<&CssString>) -> bool {
    let AttrSelectorOperation::WithValue {
        operator,
        case_sensitivity,
        value,
    } = operation
    else {
        return true;
    };
    let (a, e) = match case_sensitivity {
        CaseSensitivity::AsciiCaseInsensitive => {
            (actual.to_ascii_lowercase(), value.0.to_ascii_lowercase())
        }
        CaseSensitivity::CaseSensitive => (actual.to_string(), value.0.clone()),
    };
    match operator {
        AttrSelectorOperator::Equal => a == e,
        AttrSelectorOperator::Includes => a.split_whitespace().any(|w| w == e),
        AttrSelectorOperator::DashMatch => a == e || a.starts_with(&format!("{e}-")),
        AttrSelectorOperator::Prefix => a.starts_with(e.as_str()),
        AttrSelectorOperator::Suffix => a.ends_with(e.as_str()),
        AttrSelectorOperator::Substring => a.contains(e.as_str()),
    }
}
