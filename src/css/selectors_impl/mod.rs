//! Integration with the `selectors` crate.
//!
//! Provides:
//! - `AuroraSelectorImpl` — the `SelectorImpl` glue type.
//! - `CascadeElement` — wraps `ElementData` + ancestor/sibling context so the
//!   `selectors` crate can traverse the tree for combinators and pseudo-classes.
//! - `AurSelectorParser` — the `selectors::parser::Parser` used when calling
//!   `SelectorList::parse` from inside `cssparser::QualifiedRuleParser::parse_prelude`.

mod cascade;
mod parser;

use std::borrow::Borrow;
use std::fmt;

use cssparser::ToCss;
use selectors::parser::{NonTSPseudoClass, PseudoElement, SelectorImpl, SelectorList};

pub use cascade::element_matches;
pub use parser::AurSelectorParser;
#[cfg(any(feature = "v8", test))]
pub use parser::parse_selector_list;

// ─── CssString ───────────────────────────────────────────────────────────────

/// Newtype over `String` satisfying all bounds required by `SelectorImpl` associated types.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct CssString(pub String);

impl From<&str> for CssString {
    fn from(s: &str) -> Self {
        CssString(s.to_string())
    }
}

impl Borrow<str> for CssString {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl ToCss for CssString {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        dest.write_str(&self.0)
    }
}

impl precomputed_hash::PrecomputedHash for CssString {
    fn precomputed_hash(&self) -> u32 {
        fnv1a(&self.0)
    }
}

fn fnv1a(s: &str) -> u32 {
    let mut hash: u32 = 2166136261;
    for byte in s.bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(16777619);
    }
    hash
}

// ─── NonTSPseudoClass ─────────────────────────────────────────────────────────

/// Non-tree-structural pseudo-classes (state pseudo-classes, :lang, etc.)
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AurNonTSPseudoClass {
    Link,
    Visited,
    Hover,
    Focus,
    FocusWithin,
    Active,
    Checked,
    Disabled,
    Enabled,
    Placeholder,
    Lang(CssString),
    /// `:defined` — every element except a custom element still in the
    /// `undefined` or `failed` state.
    Defined,
    /// `:host` — matches custom elements (tag names containing `-`).
    Host,
    /// `:host(selector)` — matches custom elements that also match the inner selector.
    HostWith(Box<SelectorList<AuroraSelectorImpl>>),
    /// Catch-all for unrecognised pseudo-classes — always returns false.
    Unknown,
}

impl std::hash::Hash for AurNonTSPseudoClass {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        if let Self::Lang(s) = self {
            s.hash(state);
        }
        // HostWith: SelectorList has no Hash impl; hash nothing extra.
    }
}

impl ToCss for AurNonTSPseudoClass {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        match self {
            Self::Link => dest.write_str(":link"),
            Self::Visited => dest.write_str(":visited"),
            Self::Hover => dest.write_str(":hover"),
            Self::Focus => dest.write_str(":focus"),
            Self::FocusWithin => dest.write_str(":focus-within"),
            Self::Active => dest.write_str(":active"),
            Self::Checked => dest.write_str(":checked"),
            Self::Disabled => dest.write_str(":disabled"),
            Self::Enabled => dest.write_str(":enabled"),
            Self::Placeholder => dest.write_str("::placeholder"),
            Self::Lang(l) => write!(dest, ":lang({})", l.0),
            Self::Defined => dest.write_str(":defined"),
            Self::Host => dest.write_str(":host"),
            Self::HostWith(_) => dest.write_str(":host(...)"),
            Self::Unknown => dest.write_str(":unknown"),
        }
    }
}

impl NonTSPseudoClass for AurNonTSPseudoClass {
    type Impl = AuroraSelectorImpl;
    fn is_active_or_hover(&self) -> bool {
        matches!(self, Self::Active | Self::Hover)
    }
    fn is_user_action_state(&self) -> bool {
        matches!(
            self,
            Self::Active | Self::Hover | Self::Focus | Self::FocusWithin
        )
    }
}

// ─── PseudoElement ────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum AurPseudoElement {
    Before,
    After,
    Placeholder,
    Selection,
}

impl ToCss for AurPseudoElement {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        match self {
            Self::Before => dest.write_str("::before"),
            Self::After => dest.write_str("::after"),
            Self::Placeholder => dest.write_str("::placeholder"),
            Self::Selection => dest.write_str("::selection"),
        }
    }
}

impl PseudoElement for AurPseudoElement {
    type Impl = AuroraSelectorImpl;
}

// ─── SelectorImpl ─────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuroraSelectorImpl;

impl SelectorImpl for AuroraSelectorImpl {
    type ExtraMatchingData<'a> = std::marker::PhantomData<&'a ()>;
    type AttrValue = CssString;
    type Identifier = CssString;
    type LocalName = CssString;
    type NamespaceUrl = CssString;
    type NamespacePrefix = CssString;
    type BorrowedLocalName = str;
    type BorrowedNamespaceUrl = str;
    type NonTSPseudoClass = AurNonTSPseudoClass;
    type PseudoElement = AurPseudoElement;
}
