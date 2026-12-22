//! An element's attribute list.
//! <https://dom.spec.whatwg.org/#concept-element-attribute>
//!
//! Attributes keep the order they were added in, which script and
//! serialization can see. The map-like methods are about attributes without
//! a namespace, which is what HTML gives a meaning to; [`Attributes::find`]
//! takes a qualified name, as `getAttribute` does.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use super::node::{Node, NodePtr, ParentLink};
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
fn note_name(namespace: Option<&str>, attribute: &str, value: &str) {
    attributes_changed();
    if namespace.is_none() && matches!(attribute, "id" | "name") {
        NAMES.with_borrow_mut(|names| names.insert(name_hash(value)));
    }
}

/// One attribute of an element.
#[derive(Debug, Clone)]
pub struct Attribute {
    /// The qualified name, for example `class` or `xlink:href`.
    name: String,
    /// How much of `name` is the prefix; 0 without one.
    prefix_len: usize,
    namespace: Option<Box<str>>,
    value: String,
}

impl Attribute {
    pub fn new(
        namespace: Option<&str>,
        prefix: Option<&str>,
        local_name: &str,
        value: String,
    ) -> Self {
        Self {
            name: match prefix {
                Some(prefix) => format!("{prefix}:{local_name}"),
                None => local_name.to_string(),
            },
            prefix_len: prefix.map_or(0, str::len),
            namespace: namespace.map(Into::into),
            value,
        }
    }

    /// The qualified name.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn local_name(&self) -> &str {
        match self.prefix_len {
            0 => &self.name,
            len => &self.name[len + 1..],
        }
    }

    pub fn prefix(&self) -> Option<&str> {
        (self.prefix_len > 0).then(|| &self.name[..self.prefix_len])
    }

    pub fn namespace(&self) -> Option<&str> {
        self.namespace.as_deref()
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    /// The same attribute with another value.
    pub fn with_value(&self, value: String) -> Self {
        Self {
            name: self.name.clone(),
            prefix_len: self.prefix_len,
            namespace: self.namespace.clone(),
            value,
        }
    }

    /// Whether this is the attribute with that namespace and local name,
    /// which an element has at most one of.
    pub fn is(&self, namespace: Option<&str>, local_name: &str) -> bool {
        self.namespace() == namespace && self.local_name() == local_name
    }
}

/// The prefix does not matter: <https://dom.spec.whatwg.org/#concept-node-equals>.
impl PartialEq for Attribute {
    fn eq(&self, other: &Self) -> bool {
        self.is(other.namespace(), other.local_name()) && self.value == other.value
    }
}

impl Eq for Attribute {}

/// An `Attr` node: an attribute that script holds on its own, whether or not
/// an element has it. <https://dom.spec.whatwg.org/#interface-attr>
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttrNode {
    /// Its value is out of date while an element has the attribute.
    attribute: Attribute,
    element: ParentLink,
}

impl AttrNode {
    /// An attribute no element has.
    pub fn new(attribute: Attribute) -> Self {
        Self {
            attribute,
            element: ParentLink::default(),
        }
    }

    pub fn element(&self) -> Option<NodePtr> {
        self.element.0.upgrade()
    }

    pub fn attach(&mut self, element: &NodePtr) {
        self.element = ParentLink(std::rc::Rc::downgrade(element));
    }

    /// Its element lost it, when it had `value`.
    pub fn detach(&mut self, value: String) {
        self.attribute.value = value;
        self.element = ParentLink::default();
    }

    /// The attribute with its current value, which the element keeps.
    pub fn attribute(&self) -> Attribute {
        let (namespace, name) = (self.attribute.namespace(), self.attribute.local_name());
        let current = self.element().and_then(|element| match &*element.borrow() {
            Node::Element(el) => Some(el.attributes.find_ns(namespace, name)?.value.clone()),
            _ => None,
        });
        match current {
            Some(value) => self.attribute.with_value(value),
            None => self.attribute.clone(),
        }
    }
}

/// The ordered attributes of an element. Two lists are equal when they hold
/// the same attributes, in any order.
#[derive(Debug, Clone, Default)]
pub struct Attributes(Vec<Attribute>);

type Entry<'a> = (&'a String, &'a String);
type Iter<'a> = std::iter::Map<std::slice::Iter<'a, Attribute>, fn(&Attribute) -> Entry<'_>>;

impl Attributes {
    fn position(&self, name: &str) -> Option<usize> {
        self.0
            .iter()
            .position(|attribute| attribute.name == name && attribute.namespace.is_none())
    }

    /// The first attribute with that qualified name, in any namespace.
    pub fn find(&self, qualified_name: &str) -> Option<&Attribute> {
        self.0
            .iter()
            .find(|attribute| attribute.name == qualified_name)
    }

    pub fn find_ns(&self, namespace: Option<&str>, local_name: &str) -> Option<&Attribute> {
        self.0
            .iter()
            .find(|attribute| attribute.is(namespace, local_name))
    }

    /// Changes the value of the attribute with the same namespace and local
    /// name, or appends `attribute`; returns the value it had.
    pub fn set_ns(&mut self, attribute: Attribute) -> Option<String> {
        note_name(attribute.namespace(), &attribute.name, &attribute.value);
        let same = |known: &&mut Attribute| known.is(attribute.namespace(), attribute.local_name());
        if let Some(known) = self.0.iter_mut().find(same) {
            return Some(std::mem::replace(&mut known.value, attribute.value));
        }
        self.0.push(attribute);
        None
    }

    pub fn remove_ns(&mut self, namespace: Option<&str>, local_name: &str) -> Option<Attribute> {
        let found = |attribute: &Attribute| attribute.is(namespace, local_name);
        let index = self.0.iter().position(found)?;
        attributes_changed();
        Some(self.0.remove(index))
    }

    pub fn as_slice(&self) -> &[Attribute] {
        &self.0
    }

    /// The value of the attribute `name`.
    pub fn get(&self, name: &str) -> Option<&String> {
        self.position(name).map(|index| &self.0[index].value)
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.position(name).is_some()
    }

    /// Sets the attribute `name`, or appends one; returns the value it had.
    pub fn insert(&mut self, name: String, value: String) -> Option<String> {
        note_name(None, &name, &value);
        if let Some(index) = self.position(&name) {
            return Some(std::mem::replace(&mut self.0[index].value, value));
        }
        self.0.push(Attribute {
            name,
            prefix_len: 0,
            namespace: None,
            value,
        });
        None
    }

    /// Removes the attribute `name` and returns its value.
    pub fn remove(&mut self, name: &str) -> Option<String> {
        attributes_changed();
        self.position(name).map(|index| self.0.remove(index).value)
    }

    /// The qualified names and values of all attributes, in order.
    pub fn iter(&self) -> Iter<'_> {
        self.0
            .iter()
            .map(|attribute| (&attribute.name, &attribute.value))
    }

    /// The qualified names, in order.
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.iter().map(|(name, _)| name)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl PartialEq for Attributes {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.0.iter().all(|attribute| other.0.contains(attribute))
    }
}

impl Eq for Attributes {}

impl<'a> IntoIterator for &'a Attributes {
    type Item = Entry<'a>;
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}

impl FromIterator<(String, String)> for Attributes {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(entries: I) -> Self {
        let mut attributes = Self::default();
        for (name, value) in entries {
            attributes.insert(name, value);
        }
        attributes
    }
}

impl From<BTreeMap<String, String>> for Attributes {
    fn from(entries: BTreeMap<String, String>) -> Self {
        entries.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Attribute, Attributes};

    fn list(entries: &[(&str, &str)]) -> Attributes {
        entries
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn attributes_keep_their_order() {
        let mut attributes = list(&[("title", "t"), ("class", "c"), ("id", "i")]);
        assert_eq!(
            attributes.insert("class".into(), "d".into()),
            Some("c".into())
        );
        assert_eq!(attributes.remove("title"), Some("t".into()));
        assert_eq!(attributes.insert("title".into(), "u".into()), None);
        let names: Vec<_> = attributes.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["class", "id", "title"]);
    }

    #[test]
    fn attributes_differ_by_namespace() {
        let mut attributes = list(&[("x", "none")]);
        let namespaced = |prefix, value: &str| Attribute::new(Some("n"), prefix, "x", value.into());
        assert_eq!(attributes.set_ns(namespaced(Some("p"), "a")), None);
        assert_eq!(attributes.set_ns(namespaced(None, "b")), Some("a".into()));
        assert_eq!(attributes.get("x"), Some(&"none".to_string()));
        assert_eq!(attributes.get("p:x"), None);
        let found = attributes.find("p:x").expect("keeps its first prefix");
        assert_eq!(
            (found.prefix(), found.local_name(), found.value()),
            (Some("p"), "x", "b")
        );
        assert!(attributes.remove_ns(Some("n"), "x").is_some());
        assert_eq!(attributes, list(&[("x", "none")]));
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
