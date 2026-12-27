//! Aurora's nodes as the elements that Stylo matches selectors against.

use std::cell::RefCell;
use std::fmt;

use ::selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use ::selectors::bloom::{BLOOM_HASH_MASK, BloomFilter};
use ::selectors::context::MatchingContext;
use ::selectors::matching::ElementSelectorFlags;
use ::selectors::{Element, OpaqueElement};
use precomputed_hash::PrecomputedHash;
use style::selector_parser::{NonTSPseudoClass, PseudoElement, SelectorImpl};
use style::values::{AtomIdent, AtomString};
use style::{LocalName, Namespace};

use crate::dom::{Attribute, NodeKind, NodePtr, ShadowTreeBackend, SyntheticShadowTreeBackend};
use crate::js_v8::dom_impl::collected::is_svg;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::selectors::states;

/// The elements a query came across. Selectors want elements they can copy,
/// which an [`ElementRef`] is: a place in here.
pub(super) struct Elements<'a> {
    registry: &'a NodeRegistry,
    entries: RefCell<Vec<Entry>>,
}

struct Entry {
    node: NodePtr,
    /// Where it is among its parent's children, if that is known.
    index: Option<usize>,
}

impl<'a> Elements<'a> {
    pub(super) fn new(registry: &'a NodeRegistry) -> Self {
        Self {
            registry,
            entries: RefCell::default(),
        }
    }

    /// `None` when `node` is not an element.
    pub(super) fn add(&self, node: NodePtr, index: Option<usize>) -> Option<ElementRef<'_>> {
        if !node.is_element() {
            return None;
        }
        let mut entries = self.entries.borrow_mut();
        entries.push(Entry { node, index });
        Some(ElementRef {
            elements: self,
            at: entries.len() - 1,
        })
    }

    /// Forgets all elements, which ends the use of every [`ElementRef`].
    pub(super) fn clear(&self) {
        self.entries.borrow_mut().clear();
    }
}

#[derive(Clone, Copy)]
pub(super) struct ElementRef<'a> {
    elements: &'a Elements<'a>,
    at: usize,
}

impl fmt::Debug for ElementRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{}>", self.node().tag_name().unwrap_or_default())
    }
}

impl ElementRef<'_> {
    fn read<R>(&self, read: impl FnOnce(&NodePtr) -> R) -> R {
        read(&self.elements.entries.borrow()[self.at].node)
    }

    fn any_attribute(&self, matches: impl FnMut(&Attribute) -> bool) -> bool {
        self.read(|node| node.read_attributes(|it| it.as_slice().iter().any(matches))) == Some(true)
    }

    fn is_tag(&self, name: &str) -> bool {
        self.read(|node| node.is_tag(name))
    }

    pub(super) fn node(&self) -> NodePtr {
        self.read(NodePtr::clone)
    }

    fn parent(&self) -> Option<NodePtr> {
        self.read(NodePtr::parent)
    }

    /// The nearest element before (`step` -1) or after (1) this one.
    fn sibling(&self, step: isize) -> Option<Self> {
        let known = self.elements.entries.borrow()[self.at].index;
        self.parent()?.read_children(|siblings| {
            let here = |node: &NodePtr| siblings.iter().position(|it| it == node);
            let mut index = known.or_else(|| self.read(here))?;
            loop {
                index = index.checked_add_signed(step)?;
                let sibling = siblings.get(index)?;
                if sibling.is_element() {
                    return self.elements.add(sibling.clone(), Some(index));
                }
            }
        })
    }

    fn language_matches(&self, range: &str) -> bool {
        let mut current = Some(*self);
        while let Some(element) = current {
            let language = element.read(|node| node.attribute("lang"));
            if let Some(language) = language {
                let (start, rest) = match language.split_at_checked(range.len()) {
                    Some(parts) => parts,
                    None => return false,
                };
                return start.eq_ignore_ascii_case(range)
                    && (rest.is_empty() || rest.starts_with('-'));
            }
            current = element.parent_element();
        }
        false
    }
}

impl Element for ElementRef<'_> {
    type Impl = SelectorImpl;

    fn opaque(&self) -> OpaqueElement {
        self.read(NodePtr::opaque)
    }

    fn parent_element(&self) -> Option<Self> {
        self.elements.add(self.parent()?, None)
    }

    fn parent_node_is_shadow_root(&self) -> bool {
        self.parent()
            .is_some_and(|parent| SyntheticShadowTreeBackend.is_shadow_root(&parent))
    }

    fn containing_shadow_host(&self) -> Option<Self> {
        let host = shadow_host_around(&self.node())?;
        self.elements.add(host, None)
    }

    fn is_pseudo_element(&self) -> bool {
        false
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.sibling(-1)
    }

    fn next_sibling_element(&self) -> Option<Self> {
        self.sibling(1)
    }

    fn first_element_child(&self) -> Option<Self> {
        self.node().read_children(|children| {
            let index = children.iter().position(NodePtr::is_element)?;
            self.elements.add(children[index].clone(), Some(index))
        })
    }

    fn is_html_element_in_html_document(&self) -> bool {
        !is_svg(&self.node())
    }

    fn has_local_name(&self, local_name: &markup5ever::LocalName) -> bool {
        self.is_tag(local_name)
    }

    fn has_namespace(&self, ns: &markup5ever::Namespace) -> bool {
        *ns == namespace(&self.node())
    }

    fn is_same_type(&self, other: &Self) -> bool {
        self.node().read_tag_name(|name| other.is_tag(name)) == Some(true)
    }

    fn attr_matches(
        &self,
        ns: &NamespaceConstraint<&Namespace>,
        local_name: &LocalName,
        operation: &AttrSelectorOperation<&AtomString>,
    ) -> bool {
        self.any_attribute(|attribute| {
            attribute.local_name() == &**local_name
                && match ns {
                    NamespaceConstraint::Any => true,
                    NamespaceConstraint::Specific(ns) => {
                        attribute.namespace().unwrap_or("") == &****ns
                    }
                }
                && operation.eval_str(attribute.value())
        })
    }

    fn match_non_ts_pseudo_class(
        &self,
        pseudo_class: &NonTSPseudoClass,
        _context: &mut MatchingContext<SelectorImpl>,
    ) -> bool {
        match pseudo_class {
            NonTSPseudoClass::AnyLink | NonTSPseudoClass::Link => self.is_link(),
            NonTSPseudoClass::Defined => {
                let is_custom = |name: &str| name.contains('-');
                self.read(|node| {
                    node.is_custom_element_defined() || node.read_tag_name(is_custom) == Some(false)
                })
            }
            NonTSPseudoClass::Lang(range) => self.language_matches(range),
            _ => states::matches(self.elements.registry, &self.node(), pseudo_class),
        }
    }

    fn match_pseudo_element(
        &self,
        _pseudo_element: &PseudoElement,
        _context: &mut MatchingContext<SelectorImpl>,
    ) -> bool {
        false
    }

    fn apply_selector_flags(&self, _flags: ElementSelectorFlags) {}

    fn is_link(&self) -> bool {
        (self.is_tag("a") || self.is_tag("area")) && self.read(|node| node.has_attribute("href"))
    }

    fn is_html_slot_element(&self) -> bool {
        self.is_tag("slot")
    }

    fn has_id(&self, id: &AtomIdent, case_sensitivity: CaseSensitivity) -> bool {
        self.any_attribute(|attribute| {
            attribute.is(None, "id")
                && case_sensitivity.eq(attribute.value().as_bytes(), id.as_bytes())
        })
    }

    fn has_class(&self, name: &AtomIdent, case_sensitivity: CaseSensitivity) -> bool {
        let is_name = |class: &str| case_sensitivity.eq(class.as_bytes(), name.as_bytes());
        self.any_attribute(|attribute| {
            attribute.is(None, "class") && attribute.value().split_ascii_whitespace().any(is_name)
        })
    }

    fn has_custom_state(&self, _name: &AtomIdent) -> bool {
        false
    }

    fn imported_part(&self, _name: &AtomIdent) -> Option<AtomIdent> {
        None
    }

    fn is_part(&self, _name: &AtomIdent) -> bool {
        false
    }

    fn is_empty(&self) -> bool {
        let is_content = |child: &NodePtr| match child.kind() {
            NodeKind::Text => child.read_data(str::is_empty) == Some(false),
            kind => kind == NodeKind::Element,
        };
        self.node()
            .read_children(|children| !children.iter().any(is_content))
    }

    fn is_root(&self) -> bool {
        self.parent().is_some_and(|parent| parent.is_document())
    }

    fn add_element_unique_hashes(&self, filter: &mut BloomFilter) -> bool {
        let mut add = |hash: u32| filter.insert_hash(hash & BLOOM_HASH_MASK);
        add(namespace(&self.node()).precomputed_hash());
        let node = self.node();
        node.read_tag_name(|name| add(LocalName::from(name).precomputed_hash()));
        node.read_attributes(|attributes| {
            for attribute in attributes.as_slice() {
                let value = attribute.value();
                match attribute.local_name() {
                    "id" => add(AtomIdent::from(value).precomputed_hash()),
                    "class" => value
                        .split_ascii_whitespace()
                        .for_each(|class| add(AtomIdent::from(class).precomputed_hash())),
                    name => add(LocalName::from(name).precomputed_hash()),
                }
            }
        });
        true
    }
}

fn namespace(node: &NodePtr) -> markup5ever::Namespace {
    if is_svg(node) {
        markup5ever::ns!(svg)
    } else {
        markup5ever::ns!(html)
    }
}

/// The host of the shadow tree `node` is in.
pub(super) fn shadow_host_around(node: &NodePtr) -> Option<NodePtr> {
    let mut root = node.clone();
    loop {
        if let Some(host) = SyntheticShadowTreeBackend.host_for_shadow_root(&root) {
            return Some(host);
        }
        root = root.parent()?;
    }
}
