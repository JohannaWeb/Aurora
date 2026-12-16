use std::rc::Rc;

use crate::dom::{Node, NodePtr};
use crate::js_v8::bindings::{ElementMembers, Fallible};
use crate::js_v8::node_create::{interface_for, node_type, parent_of};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::selectors::query;
use crate::js_v8::tree::mutation;

use super::document::{
    elements_by_class_name, elements_by_tag_name, parse_selectors, selector_root,
};
use super::{Dom, Scope, attribute, document, metrics, remove_attribute, set_attribute};

/// The `NS` forms ignore the namespace, as the hand-written ones did, until
/// Aurora stores attribute namespaces.
const HTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

/// Aurora keeps no element namespace: SVG elements are the tags
/// `interface_for` maps to SVGElement, every other element is HTML.
pub(super) fn is_svg(this: &NodePtr) -> bool {
    interface_for(this) == "SVGElement"
}

pub(super) fn tag_name_of(this: &NodePtr) -> String {
    match &*this.borrow() {
        Node::Element(el) => el.tag_name.clone(),
        _ => String::new(),
    }
}

impl ElementMembers for Dom {
    fn scroll_top(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<f64> {
        Ok(metrics::scroll_offset(registry, this, true))
    }

    fn set_scroll_top(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: f64,
    ) -> Fallible<()> {
        metrics::set_scroll_offset(registry, this, true, value);
        Ok(())
    }

    fn scroll_left(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<f64> {
        Ok(metrics::scroll_offset(registry, this, false))
    }

    fn set_scroll_left(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: f64,
    ) -> Fallible<()> {
        metrics::set_scroll_offset(registry, this, false, value);
        Ok(())
    }

    fn scroll_width(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metrics::metric(registry, this, "scrollWidth"))
    }

    fn scroll_height(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metrics::metric(registry, this, "scrollHeight"))
    }

    fn client_width(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metrics::metric(registry, this, "clientWidth"))
    }

    fn client_height(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metrics::metric(registry, this, "clientHeight"))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-namespaceuri>
    fn namespace_uri(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<String>> {
        Ok(Some(
            if is_svg(this) {
                SVG_NAMESPACE
            } else {
                HTML_NAMESPACE
            }
            .to_string(),
        ))
    }

    /// Always null: Aurora keeps no prefixes.
    fn prefix(_: Scope, _: &Rc<NodeRegistry>, _: &NodePtr) -> Fallible<Option<String>> {
        Ok(None)
    }

    /// <https://dom.spec.whatwg.org/#dom-element-localname>: HTML names are
    /// lowercase; SVG names keep their case (`clipPath`).
    fn local_name(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        let name = tag_name_of(this);
        Ok(if is_svg(this) {
            name
        } else {
            name.to_ascii_lowercase()
        })
    }

    /// <https://dom.spec.whatwg.org/#dom-element-tagname>: uppercase for
    /// HTML elements (in an HTML document), as-is otherwise.
    fn tag_name(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        let name = tag_name_of(this);
        Ok(if is_svg(this) {
            name
        } else {
            name.to_ascii_uppercase()
        })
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
        Ok(matches!(&*this.borrow(), Node::Element(el) if !el.attributes.is_empty()))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-getattribute>
    fn get_attribute(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
    ) -> Fallible<Option<String>> {
        Ok(attribute(this, &name))
    }

    fn get_attribute_ns(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        _namespace: Option<String>,
        local_name: String,
    ) -> Fallible<Option<String>> {
        Ok(attribute(this, &local_name))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-setattribute>
    fn set_attribute(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, &name, &value);
        Ok(())
    }

    fn set_attribute_ns(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        _namespace: Option<String>,
        qualified_name: String,
        value: String,
    ) -> Fallible<()> {
        set_attribute(registry, this, &qualified_name, &value);
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-element-removeattribute>
    fn remove_attribute(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
    ) -> Fallible<()> {
        remove_attribute(registry, this, &name);
        Ok(())
    }

    fn remove_attribute_ns(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        _namespace: Option<String>,
        local_name: String,
    ) -> Fallible<()> {
        remove_attribute(registry, this, &local_name);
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
        let present = attribute(this, &name).is_some();
        Ok(match (present, force) {
            (false, None | Some(true)) => {
                set_attribute(registry, this, &name, "");
                true
            }
            (true, None | Some(false)) => {
                remove_attribute(registry, this, &name);
                false
            }
            (present, _) => present,
        })
    }

    /// <https://dom.spec.whatwg.org/#dom-element-hasattribute>
    fn has_attribute(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
    ) -> Fallible<bool> {
        Ok(attribute(this, &name).is_some())
    }

    fn has_attribute_ns(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        _namespace: Option<String>,
        local_name: String,
    ) -> Fallible<bool> {
        Ok(attribute(this, &local_name).is_some())
    }

    /// <https://dom.spec.whatwg.org/#dom-element-closest>
    fn closest(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        selectors: String,
    ) -> Fallible<Option<NodePtr>> {
        let parsed = parse_selectors(&selectors)?;
        let (root, document) = (selector_root(registry, this), document(registry, this));
        let mut current = Some(this.clone());
        while let Some(node) = current.filter(|n| node_type(n) == 1) {
            if query::matches_any(&node, &parsed, &root) {
                return Ok(Some(node));
            }
            current = parent_of(registry, &document, &node);
        }
        Ok(None)
    }

    /// <https://dom.spec.whatwg.org/#dom-element-matches>
    fn matches(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        selectors: String,
    ) -> Fallible<bool> {
        let parsed = parse_selectors(&selectors)?;
        Ok(query::matches_any(
            this,
            &parsed,
            &selector_root(registry, this),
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
    ) -> Fallible<Vec<NodePtr>> {
        Ok(elements_by_tag_name(this, &name))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-getelementsbyclassname>
    fn get_elements_by_class_name(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        names: String,
    ) -> Fallible<Vec<NodePtr>> {
        Ok(elements_by_class_name(this, &names))
    }

    /// <https://dom.spec.whatwg.org/#dom-element-classname>
    fn class_name(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(match &*this.borrow() {
            Node::Element(el) => el.attributes.get("class").cloned().unwrap_or_default(),
            _ => String::new(),
        })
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
