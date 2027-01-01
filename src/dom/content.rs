//! Changes what is in a node: the attributes of an element, and text. Part of
//! [`super::edit`].

use blitz_dom::NodeData;
use blitz_dom::node::{Attributes as BlitzAttributes, SpecialElementData};
use style_dom::ElementState;

use super::attributes::{self, note_name};
use super::edit::{DomError, write_element};
use super::node::Place;
use super::version::attributes_changed;
use super::{Attribute, AttributeExt, AttributeList, NodePtr, attribute};

fn write_attributes<R>(
    node: &NodePtr,
    write: impl FnOnce(&mut BlitzAttributes) -> R,
) -> Result<R, DomError> {
    write_element(node, |element| write(&mut element.attrs)).ok_or(DomError::NotSupported)
}

/// The attribute with that namespace and local name, which `node` may not have.
fn known_attribute(
    node: &NodePtr,
    namespace: Option<&str>,
    local_name: &str,
) -> Result<Option<Attribute>, DomError> {
    let find = |list: &[Attribute]| list.find_ns(namespace, local_name).cloned();
    node.read_attributes(find).ok_or(DomError::NotSupported)
}

/// Sets an attribute; returns the value it had.
fn put(node: &NodePtr, mut attribute: Attribute) -> Result<Option<String>, DomError> {
    let Place { store, id } = node.place().ok_or(DomError::NotSupported)?;
    if !store.is_rendered() {
        return write_attributes(node, |list| attributes::set(list, attribute));
    }
    let known = known_attribute(node, attribute.namespace(), attribute.local_name())?;
    if let Some(known) = &known {
        // Scripts often write the class or style that an element already has
        let is_style = matches!(attribute.local_name(), "class" | "style");
        if is_style && known.value == attribute.value {
            return Ok(Some(attribute.value));
        }
        // It keeps its prefix
        attribute.name = known.name.clone();
    }
    let (namespace, local_name) = (attribute.namespace(), attribute.local_name());
    note_name(namespace, local_name, &attribute.value);
    if store.is_shown(id) {
        store.note_change();
    }
    let set = store.mutate("setting an attribute", |mutator| {
        mutator.set_attribute(id, attribute.name.clone(), &attribute.value);
    });
    if set.is_none() {
        write_attributes(node, |list| attributes::set(list, attribute))?;
    }
    Ok(known.map(|known| known.value))
}

/// Removes an attribute and returns it.
fn take(
    node: &NodePtr,
    namespace: Option<&str>,
    local_name: &str,
) -> Result<Option<Attribute>, DomError> {
    let Place { store, id } = node.place().ok_or(DomError::NotSupported)?;
    let known = known_attribute(node, namespace, local_name)?;
    let Some(known) = known.filter(|_| store.is_rendered()) else {
        return write_attributes(node, |list| attributes::remove(list, namespace, local_name));
    };
    if store.is_shown(id) {
        store.note_change();
    }
    store.mutate("removing an attribute", |mutator| {
        mutator.clear_attribute(id, known.name.clone());
    });
    // In case the renderer broke off before it was gone
    write_attributes(node, |list| attributes::remove(list, namespace, local_name))?;
    attributes_changed();
    Ok(Some(known))
}

/// Sets an attribute that has a namespace; returns the value it had.
pub(crate) fn set_attribute_ns(node: &NodePtr, attribute: Attribute) -> Option<String> {
    put(node, attribute).ok()?
}

pub(crate) fn remove_attribute_ns(
    node: &NodePtr,
    namespace: &str,
    local_name: &str,
) -> Option<Attribute> {
    take(node, Some(namespace), local_name).ok()?
}

/// Sets an attribute; returns the value it had.
pub(crate) fn set_attribute(
    node: &NodePtr,
    name: &str,
    value: String,
) -> Result<Option<String>, DomError> {
    put(node, attribute(None, None, name, value))
}

/// Removes an attribute; returns the value it had.
pub(crate) fn remove_attribute(node: &NodePtr, name: &str) -> Result<Option<String>, DomError> {
    Ok(take(node, None, name)?.map(|removed| removed.value))
}

/// Sets the data of a text node or a comment; returns what it was.
pub(crate) fn set_text(node: &NodePtr, value: String) -> Result<String, DomError> {
    let Place { store, id } = node.place().ok_or(DomError::NotSupported)?;
    let old_value = node.read_data(str::to_string);
    let old_value = old_value.ok_or(DomError::NotSupported)?;
    let is_shown = store.is_shown(id);
    if is_shown {
        store.note_change();
        store.mutate("setting a text", |it| it.set_node_text(id, &value));
    }
    if !is_shown || store.is_damaged() {
        node.write(|node| match &mut node.data {
            NodeData::Text(text) => text.content = value,
            NodeData::Comment { contents } => *contents = value,
            _ => {}
        });
    }
    Ok(old_value)
}

/// Adds to the data of a text node; false if `node` is something else.
pub(crate) fn append_text(node: &NodePtr, more: &str) -> bool {
    let is_shown = node.place().is_some_and(|it| it.store.is_shown(it.id));
    if is_shown && let Some(text) = node.text() {
        return set_text(node, text + more).is_ok();
    }
    let append = |node: &mut blitz_dom::Node| match &mut node.data {
        NodeData::Text(text) => {
            text.content.push_str(more);
            true
        }
        _ => false,
    };
    node.write(append) == Some(true)
}

/// Shows a checkbox or radio button as checked or not, whatever its attributes
/// say. Does nothing to other nodes: what they show is in the same place.
pub(crate) fn show_checked(node: &NodePtr, checked: bool) {
    let has_box = |kind: String| matches!(&*kind.to_ascii_lowercase(), "checkbox" | "radio");
    if !node.is_tag("input") || !node.attribute("type").is_some_and(has_box) {
        return;
    }
    let Some(Place { store, id }) = node.place() else {
        return;
    };
    if store.is_shown(id) {
        store.note_change();
    }
    let mut document = store.document.borrow_mut();
    document.snapshot_node_and(id, ElementState::CHECKED, |node| {
        if let Some(element) = node.element_data_mut() {
            element.special_data = SpecialElementData::CheckboxInput(checked);
            element.set_checkbox_input_checked(checked);
        }
        node.mark_ancestors_dirty();
    });
}

/// Says whether a custom element is defined, for `:defined` in stylesheets.
pub(crate) fn set_custom_element_defined(node: &NodePtr, defined: bool) {
    let Some(Place { store, id }) = node.place().filter(|_| node.is_element()) else {
        return;
    };
    if store.is_shown(id) {
        store.note_change();
    }
    store.mutate("defining a custom element", |mutator| {
        mutator.set_custom_element_defined(id, defined);
    });
}
