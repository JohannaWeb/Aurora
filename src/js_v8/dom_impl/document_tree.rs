//! `document.documentElement`, `body`, `head`, `title`, the node factories and
//! `elementFromPoint`, read live from the tree.

use std::rc::Rc;

use crate::dom::{Attributes, NodeKind, NodePtr};
use crate::js_v8::bindings::{DocumentTreeMembers, DocumentTypeMembers, Fallible};
use crate::js_v8::node_create::track_fragment;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation;

use super::names::element_name;
use super::{Dom, Scope, element_children};

fn document_element(this: &NodePtr) -> Option<NodePtr> {
    element_children(this).next()
}

/// The first child of the html element that satisfies `keep`.
fn html_child(this: &NodePtr, keep: impl Fn(&NodePtr) -> bool) -> Option<NodePtr> {
    let html = document_element(this).filter(|html| html.is_tag("html"))?;
    element_children(&html).find(|child| keep(child))
}

/// <https://html.spec.whatwg.org/multipage/dom.html#the-title-element-2>
fn title_element(this: &NodePtr) -> Option<NodePtr> {
    let mut found = None;
    walk_elements(this, &mut |el| {
        if found.is_none() && el.is_tag("title") {
            found = Some(el.clone());
        }
    });
    found
}

fn walk_elements(node: &NodePtr, visit: &mut impl FnMut(&NodePtr)) {
    for child in element_children(node) {
        visit(&child);
        walk_elements(&child, visit);
    }
}

/// What creating an element does besides making `node`.
fn created(registry: &Rc<NodeRegistry>, node: NodePtr) -> NodePtr {
    if node.is_script() {
        crate::js_v8::script_load::created(registry, &node);
    }
    node
}

impl DocumentTypeMembers for Dom {
    fn name(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(this.doctype().unwrap_or_default().name)
    }

    fn public_id(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(this.doctype().unwrap_or_default().public_id)
    }

    fn system_id(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(this.doctype().unwrap_or_default().system_id)
    }
}

impl DocumentTreeMembers for Dom {
    /// <https://dom.spec.whatwg.org/#dom-document-doctype>
    fn doctype(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        let mut children = this.children().into_iter();
        Ok(children.find(|child| child.kind() == NodeKind::Doctype))
    }

    /// <https://dom.spec.whatwg.org/#dom-document-documentelement>
    fn document_element(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        Ok(document_element(this))
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-body>
    fn body(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        Ok(html_child(this, |child| {
            child.is_tag("body") || child.is_tag("frameset")
        }))
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-head>
    fn head(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        Ok(html_child(this, |child| child.is_tag("head")))
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#document.title>: the
    /// title element's text with ASCII whitespace stripped and collapsed.
    fn title(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        let text = title_element(this)
            .map(|title| mutation::collect_text(&title))
            .unwrap_or_default();
        Ok(text.split_ascii_whitespace().collect::<Vec<_>>().join(" "))
    }

    /// Replaces the title element's children with the text, creating the
    /// element in the head when there is none.
    fn set_title(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        let title = match title_element(this) {
            Some(title) => title,
            None => {
                let Some(head) = html_child(this, |child| child.is_tag("head")) else {
                    return Ok(());
                };
                let title = this.new_html_element("title", Attributes::default());
                mutation::apply_dom_mutation(
                    registry,
                    mutation::DomMutation::AppendChild {
                        parent: &head,
                        child: &title,
                    },
                );
                title
            }
        };
        mutation::apply_dom_mutation(
            registry,
            mutation::DomMutation::SetTextContent {
                node: &title,
                text: value,
            },
        );
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-document-createelement>: an HTML
    /// document lowercases the name.
    fn create_element(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        local_name: String,
    ) -> Fallible<NodePtr> {
        let node = this.new_html_element(local_name.to_ascii_lowercase(), Attributes::default());
        Ok(created(registry, node))
    }

    /// <https://dom.spec.whatwg.org/#dom-document-createelementns>
    fn create_element_ns(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        namespace: Option<String>,
        qualified_name: String,
    ) -> Fallible<NodePtr> {
        let name = element_name(namespace, &qualified_name)?;
        let node = this.new_element(name, Attributes::default());
        Ok(created(registry, node))
    }

    fn create_document_fragment(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
    ) -> Fallible<NodePtr> {
        let fragment = this.new_fragment();
        track_fragment(scope, registry, this, &fragment);
        Ok(fragment)
    }

    fn create_text_node(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        data: String,
    ) -> Fallible<NodePtr> {
        Ok(this.new_text(data))
    }

    fn create_comment(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        data: String,
    ) -> Fallible<NodePtr> {
        Ok(this.new_comment(data))
    }

    /// Hit-tests the layout, which only the page has.
    fn element_from_point(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        x: f64,
        y: f64,
    ) -> Fallible<Option<NodePtr>> {
        if !registry.is_page(this) {
            return Ok(None);
        }
        Ok(registry.hit_test(x as f32, y as f32))
    }
}
