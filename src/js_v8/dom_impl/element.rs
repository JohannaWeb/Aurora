use std::rc::Rc;

use crate::dom::{Attribute, NodePtr, qualified_name};
use crate::js_v8::bindings::{ElementMembers, Fallible};
use crate::js_v8::collections::{Collection, View};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::selectors;
use crate::js_v8::tree::mutation;

use super::document::parse_selectors;
use super::{Dom, Scope, attribute, attributes, names, remove_attribute, set_attribute};

/// <https://dom.spec.whatwg.org/#element-html-uppercased-qualified-name>, in
/// an HTML document. "" for nodes that are not elements.
pub(in crate::js_v8) fn tag_name_of(this: &NodePtr) -> String {
    let mut name = this.read_name(|name| qualified_name(name).into_owned());
    if let Some(name) = name.as_mut().filter(|_| this.is_html()) {
        name.make_ascii_uppercase();
    }
    name.unwrap_or_default()
}

impl ElementMembers for Dom {
    reflect_string!(slot, set_slot, "slot");

    /// <https://dom.spec.whatwg.org/#dom-element-namespaceuri>
    fn namespace_uri(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<String>> {
        let namespace = this.read_name(|name| name.ns.to_string());
        Ok(namespace.filter(|namespace| !namespace.is_empty()))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-prefix>
    fn prefix(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<String>> {
        Ok(this
            .read_name(|name| name.prefix.as_ref().map(ToString::to_string))
            .flatten())
    }

    /// <https://dom.spec.whatwg.org/#dom-element-localname>
    fn local_name(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        let name = this.read_name(|name| name.local.to_string());
        Ok(name.unwrap_or_default())
    }

    /// <https://dom.spec.whatwg.org/#dom-element-tagname>
    fn tag_name(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(tag_name_of(this))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-id>
    fn id(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "id").unwrap_or_default())
    }

    /// Clearing removes the attribute, as the hand-written accessor did.
    fn set_id(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        if value.is_empty() {
            remove_attribute(registry, this, "id");
        } else {
            set_attribute(registry, this, "id", &value);
        }
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-element-hasattributes>
    fn has_attributes(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(this.read_attributes(|attributes| !attributes.is_empty()) == Some(true))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-getattribute>
    fn get_attribute(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
    ) -> Fallible<Option<String>> {
        Ok(attributes::find(this, name, |found| found.value.clone()))
    }

    fn get_attribute_ns(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        namespace: Option<String>,
        local_name: String,
    ) -> Fallible<Option<String>> {
        let namespace = namespace.as_deref();
        Ok(attributes::find_ns(this, namespace, &local_name, |found| {
            found.value.clone()
        }))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-setattribute>
    fn set_attribute(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
        value: String,
    ) -> Fallible<()> {
        attributes::set_by_name(registry, this, name, value)
    }

    /// <https://dom.spec.whatwg.org/#dom-element-setattributens>
    fn set_attribute_ns(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        namespace: Option<String>,
        qualified_name: String,
        value: String,
    ) -> Fallible<()> {
        let name = names::attribute_name(namespace, &qualified_name)?;
        attributes::set(registry, this, Attribute { name, value });
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-element-removeattribute>
    fn remove_attribute(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
    ) -> Fallible<()> {
        if let Some(found) = attributes::find(this, name, Attribute::clone) {
            attributes::remove(registry, this, &found);
        }
        Ok(())
    }

    fn remove_attribute_ns(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        namespace: Option<String>,
        local_name: String,
    ) -> Fallible<()> {
        let namespace = namespace.as_deref();
        if let Some(found) = attributes::find_ns(this, namespace, &local_name, Attribute::clone) {
            attributes::remove(registry, this, &found);
        }
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-element-toggleattribute>: adds the
    /// attribute (as "") unless `force` is false, removes it unless `force`
    /// is true, and returns whether it is present afterwards.
    fn toggle_attribute(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
        force: Option<bool>,
    ) -> Fallible<bool> {
        let name = names::valid_attribute_name(name)?;
        let known = attributes::find(this, name.clone(), Attribute::clone);
        Ok(match (known, force) {
            (None, None | Some(true)) => {
                attributes::set_by_name(registry, this, name, String::new())?;
                true
            }
            (Some(known), None | Some(false)) => {
                attributes::remove(registry, this, &known);
                false
            }
            (known, _) => known.is_some(),
        })
    }

    /// <https://dom.spec.whatwg.org/#dom-element-hasattribute>
    fn has_attribute(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
    ) -> Fallible<bool> {
        Ok(attributes::find(this, name, |_| ()).is_some())
    }

    fn has_attribute_ns(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        namespace: Option<String>,
        local_name: String,
    ) -> Fallible<bool> {
        Ok(attributes::find_ns(this, namespace.as_deref(), &local_name, |_| ()).is_some())
    }

    /// <https://dom.spec.whatwg.org/#dom-element-closest>
    fn closest(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        selectors: String,
    ) -> Fallible<Option<NodePtr>> {
        Ok(selectors::closest(
            registry,
            this,
            &parse_selectors(&selectors)?,
        ))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-matches>
    fn matches(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        selectors: String,
    ) -> Fallible<bool> {
        Ok(selectors::matches(
            registry,
            this,
            &parse_selectors(&selectors)?,
        ))
    }

    fn webkit_matches_selector(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        selectors: String,
    ) -> Fallible<bool> {
        <Dom as ElementMembers>::matches(scope, registry, this, selectors)
    }

    /// <https://dom.spec.whatwg.org/#dom-element-getelementsbytagname>
    fn get_elements_by_tag_name(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
    ) -> Fallible<Collection> {
        Ok(Collection::named(View::ByTag, this, name))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-getelementsbyclassname>
    fn get_elements_by_class_name(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        names: String,
    ) -> Fallible<Collection> {
        Ok(Collection::named(View::ByClass, this, names))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-classname>
    fn class_name(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(attribute(this, "class").unwrap_or_default())
    }

    /// Clearing removes the attribute, as the hand-written accessor did.
    fn set_class_name(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        let mutation = if value.is_empty() {
            mutation::DomMutation::RemoveAttribute {
                node: this,
                name: "class",
            }
        } else {
            mutation::DomMutation::SetAttribute {
                node: this,
                name: "class",
                value: &value,
            }
        };
        mutation::apply_dom_mutation(registry, mutation);
        Ok(())
    }
}
