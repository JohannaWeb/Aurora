//! Aurora's nodes as the elements that Stylo matches selectors against.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use ::selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use ::selectors::bloom::{BLOOM_HASH_MASK, BloomFilter};
use ::selectors::context::MatchingContext;
use ::selectors::matching::ElementSelectorFlags;
use ::selectors::{Element, OpaqueElement};
use precomputed_hash::PrecomputedHash;
use style::selector_parser::{NonTSPseudoClass, PseudoElement, SelectorImpl};
use style::values::{AtomIdent, AtomString};
use style::{LocalName, Namespace};

use crate::dom::{ElementNode, Node, NodePtr, ShadowTreeBackend, SyntheticShadowTreeBackend};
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
        if !is_element(&node) {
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

fn is_element(node: &NodePtr) -> bool {
    matches!(&*node.borrow(), Node::Element(el) if el.tag_name != "#document-fragment")
}

pub(super) fn children(node: &Node) -> &[NodePtr] {
    match node {
        Node::Element(el) => &el.children,
        Node::Document { children, .. } => children,
        _ => &[],
    }
}

#[derive(Clone, Copy)]
pub(super) struct ElementRef<'a> {
    elements: &'a Elements<'a>,
    at: usize,
}

impl fmt::Debug for ElementRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.read(|el| write!(f, "<{}>", el.tag_name))
    }
}

impl ElementRef<'_> {
    fn read<R>(&self, read: impl FnOnce(&ElementNode) -> R) -> R {
        match &*self.elements.entries.borrow()[self.at].node.borrow() {
            Node::Element(el) => read(el),
            _ => unreachable!("only elements are added"),
        }
    }

    pub(super) fn node(&self) -> NodePtr {
        self.elements.entries.borrow()[self.at].node.clone()
    }

    fn parent(&self) -> Option<NodePtr> {
        self.read(|el| el.parent.0.upgrade())
    }

    /// The nearest element before (`step` -1) or after (1) this one.
    fn sibling(&self, step: isize) -> Option<Self> {
        let parent = self.parent()?;
        let parent = parent.borrow();
        let siblings = children(&parent);
        let mut index = {
            let entry = &self.elements.entries.borrow()[self.at];
            let here = |sibling: &NodePtr| Rc::ptr_eq(sibling, &entry.node);
            match entry.index {
                Some(index) => index,
                None => siblings.iter().position(here)?,
            }
        };
        loop {
            index = index.checked_add_signed(step)?;
            let sibling = siblings.get(index)?;
            if is_element(sibling) {
                return self.elements.add(sibling.clone(), Some(index));
            }
        }
    }

    fn language_matches(&self, range: &str) -> bool {
        let mut current = Some(*self);
        while let Some(element) = current {
            let language = element.read(|el| el.attributes.get("lang").cloned());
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
        OpaqueElement::new(&*self.elements.entries.borrow()[self.at].node)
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
        let first = self.read(|el| {
            let index = el.children.iter().position(is_element)?;
            Some((el.children[index].clone(), index))
        });
        first.and_then(|(child, index)| self.elements.add(child, Some(index)))
    }

    fn is_html_element_in_html_document(&self) -> bool {
        !is_svg(&self.node())
    }

    fn has_local_name(&self, local_name: &markup5ever::LocalName) -> bool {
        self.read(|el| el.tag_name == **local_name)
    }

    fn has_namespace(&self, ns: &markup5ever::Namespace) -> bool {
        *ns == namespace(&self.node())
    }

    fn is_same_type(&self, other: &Self) -> bool {
        self.read(|el| other.read(|other| el.tag_name == other.tag_name))
    }

    fn attr_matches(
        &self,
        ns: &NamespaceConstraint<&Namespace>,
        local_name: &LocalName,
        operation: &AttrSelectorOperation<&AtomString>,
    ) -> bool {
        self.read(|el| {
            el.attributes.as_slice().iter().any(|attribute| {
                attribute.local_name() == &**local_name
                    && match ns {
                        NamespaceConstraint::Any => true,
                        NamespaceConstraint::Specific(ns) => {
                            attribute.namespace().unwrap_or("") == &****ns
                        }
                    }
                    && operation.eval_str(attribute.value())
            })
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
                self.read(|el| el.custom_element_defined || !el.tag_name.contains('-'))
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
        self.read(|el| {
            matches!(el.tag_name.as_str(), "a" | "area") && el.attributes.contains_key("href")
        })
    }

    fn is_html_slot_element(&self) -> bool {
        self.read(|el| el.tag_name == "slot")
    }

    fn has_id(&self, id: &AtomIdent, case_sensitivity: CaseSensitivity) -> bool {
        self.read(|el| {
            let known = el.attributes.get("id");
            known.is_some_and(|known| case_sensitivity.eq(known.as_bytes(), id.as_bytes()))
        })
    }

    fn has_class(&self, name: &AtomIdent, case_sensitivity: CaseSensitivity) -> bool {
        self.read(|el| {
            let classes = el.attributes.get("class").map_or("", String::as_str);
            classes
                .split_ascii_whitespace()
                .any(|class| case_sensitivity.eq(class.as_bytes(), name.as_bytes()))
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
        self.read(|el| {
            !el.children.iter().any(|child| match &*child.borrow() {
                Node::Element(_) => true,
                Node::Text(text) => !text.content.is_empty(),
                _ => false,
            })
        })
    }

    fn is_root(&self) -> bool {
        self.parent()
            .is_some_and(|parent| matches!(&*parent.borrow(), Node::Document { .. }))
    }

    fn add_element_unique_hashes(&self, filter: &mut BloomFilter) -> bool {
        let mut add = |hash: u32| filter.insert_hash(hash & BLOOM_HASH_MASK);
        add(namespace(&self.node()).precomputed_hash());
        self.read(|el| {
            add(LocalName::from(el.tag_name.as_str()).precomputed_hash());
            for attribute in el.attributes.as_slice() {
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
        root = crate::dom::parent_ptr(&root)?;
    }
}
