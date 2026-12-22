pub use super::selectors_impl::AuroraSelectorImpl;

/// A CSS selector parsed by the `selectors` crate.
pub type Selector = selectors::parser::Selector<AuroraSelectorImpl>;

/// Specificity as a u32 (packed 0xAA_BB_CC: A=id, B=class, C=type).
#[allow(dead_code)]
pub type Specificity = u32;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ElementData {
    pub tag_name: String,
    pub attributes: crate::dom::Attributes,
    /// Mirrors `ElementNode::custom_element_defined` for the `:defined`
    /// selector. Non-custom elements are always defined, so `false` here only
    /// means "a custom element that has not upgraded".
    pub custom_element_defined: bool,
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub selector: Selector,
    pub declarations: Vec<Declaration>,
    pub origin: Origin,
    pub source_order: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    UserAgent,
    Author,
}

impl Origin {
    pub fn normal_rank(self) -> u8 {
        match self {
            Self::UserAgent => 0,
            Self::Author => 1,
        }
    }

    pub fn important_rank(self) -> u8 {
        match self {
            Self::Author => 0,
            Self::UserAgent => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    pub name: String,
    pub value: String,
    pub important: bool,
}
