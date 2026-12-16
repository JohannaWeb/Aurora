//! `document.documentElement`, `body`, `head`, `title`, `getElementById`,
//! the node factories and `elementFromPoint`, read live from the tree.

use std::rc::Rc;

use crate::dom::{Node, NodePtr};
use crate::js_v8::bindings::{DocumentTreeMembers, Fallible};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::selectors::query;
use crate::js_v8::tree::mutation;

use super::element::is_svg;
use super::{Dom, Scope, element_children, local_name};

fn is_html(node: &NodePtr, name: &str) -> bool {
    !is_svg(node) && local_name(node) == name
}

fn document_element(this: &NodePtr) -> Option<NodePtr> {
    element_children(this).next()
}

/// The first child of the html element that satisfies `keep`.
fn html_child(this: &NodePtr, keep: impl Fn(&NodePtr) -> bool) -> Option<NodePtr> {
    let html = document_element(this).filter(|html| is_html(html, "html"))?;
    element_children(&html).find(|child| keep(child))
}

/// <https://html.spec.whatwg.org/multipage/dom.html#the-title-element-2>
fn title_element(this: &NodePtr) -> Option<NodePtr> {
    let mut found = None;
    walk_elements(this, &mut |el| {
        if found.is_none() && is_html(el, "title") {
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

impl DocumentTreeMembers for Dom {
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
            is_html(child, "body") || is_html(child, "frameset")
        }))
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-head>
    fn head(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        Ok(html_child(this, |child| is_html(child, "head")))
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
                let Some(head) = html_child(this, |child| is_html(child, "head")) else {
                    return Ok(());
                };
                let title = Node::element("title".to_string(), vec![]);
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

    /// <https://dom.spec.whatwg.org/#dom-nonelementparentnode-getelementbyid>
    fn get_element_by_id(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        element_id: String,
    ) -> Fallible<Option<NodePtr>> {
        Ok(query::find_by_id(this, &element_id))
    }

    /// <https://dom.spec.whatwg.org/#dom-document-createelement>: an HTML
    /// document lowercases the name.
    fn create_element(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        _: &NodePtr,
        local_name: String,
    ) -> Fallible<NodePtr> {
        let node = Node::element(local_name.to_ascii_lowercase(), vec![]);
        if is_html(&node, "script") {
            crate::js_v8::script_load::created(registry, &node);
        }
        Ok(node)
    }

    fn create_text_node(
        _: Scope,
        _: &Rc<NodeRegistry>,
        _: &NodePtr,
        data: String,
    ) -> Fallible<NodePtr> {
        Ok(Node::text(data))
    }

    fn create_comment(
        _: Scope,
        _: &Rc<NodeRegistry>,
        _: &NodePtr,
        data: String,
    ) -> Fallible<NodePtr> {
        Ok(Node::comment(data))
    }

    /// Hit-tests the layout.
    fn element_from_point(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        _: &NodePtr,
        x: f64,
        y: f64,
    ) -> Fallible<Option<NodePtr>> {
        Ok(registry.hit_test(x as f32, y as f32))
    }
}
