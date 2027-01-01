//! An element's attribute list.
//! <https://dom.spec.whatwg.org/#concept-element-attribute>
//!
//! Attributes keep the order they were added in, which script and
//! serialization can see. The map-like methods are about attributes without
//! a namespace, which is what HTML gives a meaning to; [`Attributes::find`]
//! takes a qualified name, as `getAttribute` does.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::{Deref, DerefMut};

pub use blitz_dom::Attribute;
use blitz_dom::node::Attributes as BlitzAttributes;
use markup5ever::{LocalName, Namespace, Prefix, QualName, ns};

use super::NodePtr;
use super::version::attributes_changed;

thread_local! {
    /// Hashes of every `id` and `name` an element of this thread ever had.
    static NAMES: RefCell<HashSet<u64>> = RefCell::default();
}

fn name_hash(name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

/// Whether an element can have the `id` or `name`. False means that none
/// has, without a look at the tree.
pub(crate) fn may_be_named(name: &str) -> bool {
    NAMES.with_borrow(|names| names.contains(&name_hash(name)))
}

/// To be called with each value an attribute gets.
pub(super) fn note_name(namespace: Option<&str>, attribute: &str, value: &str) {
    attributes_changed();
    if namespace.is_none() && matches!(attribute, "id" | "name") {
        NAMES.with_borrow_mut(|names| names.insert(name_hash(value)));
    }
}

/// An attribute, whose namespace is "" without one.
pub fn attribute(
    namespace: Option<&str>,
    prefix: Option<&str>,
    local_name: &str,
    value: String,
) -> Attribute {
    let name = QualName {
        prefix: prefix.map(Prefix::from),
        ns: namespace.map_or(ns!(), Namespace::from),
        local: LocalName::from(local_name),
    };
    Attribute { name, value }
}

/// With its prefix, for example `class` or `xlink:href`.
pub(crate) fn qualified_name(name: &QualName) -> Cow<'_, str> {
    match &name.prefix {
        Some(prefix) => Cow::Owned(format!("{prefix}:{}", name.local)),
        None => Cow::Borrowed(&name.local),
    }
}

pub trait AttributeExt {
    /// With its prefix, for example `class` or `xlink:href`.
    fn qualified_name(&self) -> Cow<'_, str>;

    fn local_name(&self) -> &str;

    fn prefix(&self) -> Option<&str>;

    fn namespace(&self) -> Option<&str>;

    /// Whether this is the attribute with that namespace and local name,
    /// which an element has at most one of.
    fn is(&self, namespace: Option<&str>, local_name: &str) -> bool {
        self.namespace() == namespace && self.local_name() == local_name
    }
}

impl AttributeExt for Attribute {
    fn qualified_name(&self) -> Cow<'_, str> {
        qualified_name(&self.name)
    }

    fn local_name(&self) -> &str {
        &self.name.local
    }

    fn prefix(&self) -> Option<&str> {
        self.name.prefix.as_deref()
    }

    fn namespace(&self) -> Option<&str> {
        let namespace: &str = &self.name.ns;
        (!namespace.is_empty()).then_some(namespace)
    }
}

/// What to look for among the attributes of an element.
pub trait AttributeList {
    /// The first attribute with that qualified name, in any namespace.
    fn find(&self, qualified_name: &str) -> Option<&Attribute>;

    fn find_ns(&self, namespace: Option<&str>, local_name: &str) -> Option<&Attribute>;

    /// The value of the attribute `name`, one without a namespace.
    fn value_of(&self, name: &str) -> Option<&String> {
        self.find_ns(None, name).map(|attribute| &attribute.value)
    }
}

impl AttributeList for [Attribute] {
    fn find(&self, qualified_name: &str) -> Option<&Attribute> {
        self.iter().find(|it| it.qualified_name() == qualified_name)
    }

    fn find_ns(&self, namespace: Option<&str>, local_name: &str) -> Option<&Attribute> {
        self.iter().find(|it| it.is(namespace, local_name))
    }
}

/// An `Attr` node: an attribute that script holds on its own, whether or not
/// an element has it. <https://dom.spec.whatwg.org/#interface-attr>
#[derive(Clone)]
pub struct AttrNode {
    /// Its value is out of date while an element has the attribute.
    attribute: Attribute,
    element: Option<NodePtr>,
}

impl AttrNode {
    /// An attribute no element has.
    pub fn new(attribute: Attribute) -> Self {
        Self {
            attribute,
            element: None,
        }
    }

    pub fn element(&self) -> Option<NodePtr> {
        self.element.clone()
    }

    pub fn attach(&mut self, element: &NodePtr) {
        self.element = Some(element.clone());
    }

    /// Its element lost it, when it had `value`.
    pub fn detach(&mut self, value: String) {
        self.attribute.value = value;
        self.element = None;
    }

    /// The attribute with its current value, which the element keeps.
    pub fn attribute(&self) -> Attribute {
        let (namespace, name) = (self.attribute.namespace(), self.attribute.local_name());
        let value = |list: &[Attribute]| Some(list.find_ns(namespace, name)?.value.clone());
        let element = self.element.as_ref();
        match element.and_then(|it| it.read_attributes(value)?) {
            Some(value) => Attribute {
                name: self.attribute.name.clone(),
                value,
            },
            None => self.attribute.clone(),
        }
    }
}

/// The ordered attributes of an element. Two lists are equal when they hold
/// the same attributes, in any order and with any prefix:
/// <https://dom.spec.whatwg.org/#concept-node-equals>.
#[derive(Debug, Clone, Default)]
pub struct Attributes(Vec<Attribute>);

impl Attributes {
    /// See [`set`].
    pub fn set(&mut self, attribute: Attribute) -> Option<String> {
        if let Some(known) = find_mut(&mut self.0, &attribute) {
            return Some(std::mem::replace(&mut known.value, attribute.value));
        }
        self.0.push(attribute);
        None
    }

    pub(super) fn into_vec(self) -> Vec<Attribute> {
        self.0
    }
}

/// The attribute with the same namespace and local name, which is about to get
/// the value of `attribute`.
fn find_mut<'a>(list: &'a mut [Attribute], attribute: &Attribute) -> Option<&'a mut Attribute> {
    let (namespace, local_name) = (attribute.namespace(), attribute.local_name());
    note_name(namespace, local_name, &attribute.value);
    list.iter_mut().find(|it| it.is(namespace, local_name))
}

/// Changes the value of the attribute with the same namespace and local name,
/// or appends `attribute`; returns the value it had.
pub(super) fn set(list: &mut BlitzAttributes, attribute: Attribute) -> Option<String> {
    if let Some(known) = find_mut(list, &attribute) {
        return Some(std::mem::replace(&mut known.value, attribute.value));
    }
    list.push(attribute);
    None
}

pub(super) fn remove(
    list: &mut BlitzAttributes,
    namespace: Option<&str>,
    local_name: &str,
) -> Option<Attribute> {
    let index = list.iter().position(|it| it.is(namespace, local_name))?;
    attributes_changed();
    Some(DerefMut::deref_mut(list).remove(index))
}

impl Deref for Attributes {
    type Target = [Attribute];

    fn deref(&self) -> &[Attribute] {
        &self.0
    }
}

impl PartialEq for Attributes {
    fn eq(&self, other: &Self) -> bool {
        let is_in_other = |it: &Attribute| {
            let same = other.find_ns(it.namespace(), it.local_name());
            same.is_some_and(|same| same.value == it.value)
        };
        self.len() == other.len() && self.iter().all(is_in_other)
    }
}

impl Eq for Attributes {}

impl FromIterator<(String, String)> for Attributes {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(entries: I) -> Self {
        let mut attributes = Self::default();
        for (name, value) in entries {
            attributes.set(attribute(None, None, &name, value));
        }
        attributes
    }
}

/// Those of another element.
impl From<&[Attribute]> for Attributes {
    fn from(attributes: &[Attribute]) -> Self {
        Self(attributes.to_vec())
    }
}

impl From<BTreeMap<String, String>> for Attributes {
    fn from(entries: BTreeMap<String, String>) -> Self {
        entries.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Attribute, AttributeExt, AttributeList, Attributes, BlitzAttributes};
    use super::{attribute, remove, set};

    fn list(entries: &[(&str, &str)]) -> Attributes {
        entries
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    fn of_element(entries: &[(&str, &str)]) -> BlitzAttributes {
        BlitzAttributes::new(list(entries).into_vec())
    }

    fn plain(name: &str, value: &str) -> Attribute {
        attribute(None, None, name, value.into())
    }

    #[test]
    fn attributes_keep_their_order() {
        let mut attributes = of_element(&[("title", "t"), ("class", "c"), ("id", "i")]);
        assert_eq!(set(&mut attributes, plain("class", "d")), Some("c".into()));
        let removed = remove(&mut attributes, None, "title");
        assert_eq!(removed, Some(plain("title", "t")));
        assert_eq!(set(&mut attributes, plain("title", "u")), None);
        let names: Vec<_> = attributes.iter().map(|it| it.local_name()).collect();
        assert_eq!(names, ["class", "id", "title"]);
    }

    #[test]
    fn attributes_differ_by_namespace() {
        let mut attributes = of_element(&[("x", "none")]);
        let namespaced = |prefix, value: &str| attribute(Some("n"), prefix, "x", value.into());
        assert_eq!(set(&mut attributes, namespaced(Some("p"), "a")), None);
        let known = set(&mut attributes, namespaced(None, "b"));
        assert_eq!(known, Some("a".into()));
        assert_eq!(attributes.value_of("x"), Some(&"none".to_string()));
        assert_eq!(attributes.value_of("p:x"), None);
        let found = attributes.find("p:x").expect("keeps its first prefix");
        assert_eq!(
            (found.prefix(), found.local_name(), &*found.value),
            (Some("p"), "x", "b")
        );
        assert!(remove(&mut attributes, Some("n"), "x").is_some());
        assert_eq!(Attributes::from(&attributes[..]), list(&[("x", "none")]));
    }

    #[test]
    fn equality_ignores_order() {
        assert_eq!(
            list(&[("a", "1"), ("b", "2")]),
            list(&[("b", "2"), ("a", "1")])
        );
        assert_ne!(
            list(&[("a", "1"), ("b", "2")]),
            list(&[("a", "1"), ("b", "3")])
        );
        assert_ne!(list(&[("a", "1")]), list(&[("a", "1"), ("b", "2")]));
    }
}
