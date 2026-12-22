//! An element's attribute list.
//! <https://dom.spec.whatwg.org/#concept-element-attribute>
//!
//! Attributes keep the order they were added in, which script and
//! serialization can see. The map-like methods take qualified names, as
//! `getAttribute` does.

use std::collections::BTreeMap;

/// One attribute of an element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    /// The qualified name, for example `class` or `xlink:href`.
    name: String,
    value: String,
}

/// The ordered attributes of an element. Two lists are equal when they hold
/// the same attributes, in any order.
#[derive(Debug, Clone, Default)]
pub struct Attributes(Vec<Attribute>);

type Entry<'a> = (&'a String, &'a String);
type Iter<'a> = std::iter::Map<std::slice::Iter<'a, Attribute>, fn(&Attribute) -> Entry<'_>>;

impl Attributes {
    fn position(&self, name: &str) -> Option<usize> {
        self.0.iter().position(|attribute| attribute.name == name)
    }

    /// The value of the first attribute named `name`.
    pub fn get(&self, name: &str) -> Option<&String> {
        self.position(name).map(|index| &self.0[index].value)
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.position(name).is_some()
    }

    /// Sets the first attribute named `name`, or appends one; returns the
    /// value it had.
    pub fn insert(&mut self, name: String, value: String) -> Option<String> {
        if let Some(index) = self.position(&name) {
            return Some(std::mem::replace(&mut self.0[index].value, value));
        }
        self.0.push(Attribute { name, value });
        None
    }

    /// Removes the first attribute named `name` and returns its value.
    pub fn remove(&mut self, name: &str) -> Option<String> {
        self.position(name).map(|index| self.0.remove(index).value)
    }

    /// The qualified names and values, in order.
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
    use super::Attributes;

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
