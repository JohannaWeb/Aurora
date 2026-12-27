use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::bindings::{
    Error, Fallible, InnerHTMLMembers, NodeOrString, NonDocumentTypeChildNodeMembers,
    NonElementParentNodeMembers, ParentNodeMembers,
};
use crate::js_v8::collections::{Collection, View};
use crate::js_v8::node_create::{child_nodes_of, inner_html_target, parsed_html_nodes, sibling_of};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::selectors::query;
use crate::js_v8::tree::{mutation, navigation};

use super::child_node::nodes_into_a_node;
use super::document::{parse_selectors, selector_root};
use super::tree_helpers::insert;
use super::{Dom, Scope, element_children};

impl NonElementParentNodeMembers for Dom {
    /// <https://dom.spec.whatwg.org/#dom-nonelementparentnode-getelementbyid>
    fn get_element_by_id(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        element_id: String,
    ) -> Fallible<Option<NodePtr>> {
        Ok(query::find_by_id(this, &element_id))
    }
}

impl ParentNodeMembers for Dom {
    /// <https://dom.spec.whatwg.org/#dom-parentnode-prepend>
    fn prepend(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        nodes: Vec<NodeOrString>,
    ) -> Fallible<()> {
        let Some(node) = nodes_into_a_node(registry, nodes)? else {
            return Ok(());
        };
        let first = navigation::first_child(this, false);
        insert(scope, registry, this, &node, |parent, node| {
            mutation::DomMutation::InsertBefore {
                parent,
                new_child: node,
                ref_child: first.as_ref(),
            }
        })
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-append>
    fn append(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        nodes: Vec<NodeOrString>,
    ) -> Fallible<()> {
        let Some(node) = nodes_into_a_node(registry, nodes)? else {
            return Ok(());
        };
        insert(scope, registry, this, &node, |parent, child| {
            mutation::DomMutation::AppendChild { parent, child }
        })
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-replacechildren>: checks
    /// the insertion is valid, removes every child, then appends the new
    /// node (detaching it from wherever it was).
    fn replace_children(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        nodes: Vec<NodeOrString>,
    ) -> Fallible<()> {
        let node = nodes_into_a_node(registry, nodes)?;
        if let Some(message) = node
            .as_ref()
            .and_then(|node| mutation::hierarchy_error(this, node))
        {
            return Err(Error::Dom {
                name: "HierarchyRequestError",
                message: message.into(),
            });
        }
        for child in child_nodes_of(this) {
            mutation::apply_dom_mutation(
                registry,
                mutation::DomMutation::RemoveChild {
                    parent: this,
                    child: &child,
                },
            );
        }
        registry.mark_layout_dirty(this);
        match node {
            Some(node) => insert(scope, registry, this, &node, |parent, child| {
                mutation::DomMutation::AppendChild { parent, child }
            }),
            None => Ok(()),
        }
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-queryselector>
    fn query_selector(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        selectors: String,
    ) -> Fallible<Option<NodePtr>> {
        let parsed = parse_selectors(&selectors)?;
        Ok(query::first_match(
            &selector_root(registry, this),
            &parsed,
            this,
        ))
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-queryselectorall>
    fn query_selector_all(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        selectors: String,
    ) -> Fallible<Collection> {
        let parsed = parse_selectors(&selectors)?;
        let nodes = query::all_matches(&selector_root(registry, this), &parsed, this);
        Ok(Collection::fixed(this, nodes))
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-children>
    fn children(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Collection> {
        Ok(Collection::live(View::Children, this))
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-firstelementchild>
    fn first_element_child(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        Ok(element_children(this).next())
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-lastelementchild>
    fn last_element_child(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        Ok(element_children(this).next_back())
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-childelementcount>
    fn child_element_count(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<u32> {
        Ok(element_children(this).count() as u32)
    }
}

impl NonDocumentTypeChildNodeMembers for Dom {
    /// <https://dom.spec.whatwg.org/#dom-nondocumenttypechildnode-previouselementsibling>
    fn previous_element_sibling(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        Ok(sibling_of(this, -1, true))
    }

    /// <https://dom.spec.whatwg.org/#dom-nondocumenttypechildnode-nextelementsibling>
    fn next_element_sibling(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        Ok(sibling_of(this, 1, true))
    }
}

impl InnerHTMLMembers for Dom {
    /// <https://html.spec.whatwg.org/multipage/dynamic-markup-insertion.html#dom-element-innerhtml>;
    /// a template reads and writes its content fragment.
    fn inner_html(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        let target = inner_html_target(this);
        Ok(child_nodes_of(&target)
            .iter()
            .map(crate::dom::serialize_outer_html)
            .collect())
    }

    fn set_inner_html(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        let target = inner_html_target(this);
        let children = parsed_html_nodes(this, &value);
        mutation::apply_dom_mutation(
            registry,
            mutation::DomMutation::ReplaceChildren {
                node: &target,
                children,
            },
        );
        registry.mark_layout_dirty(this);
        Ok(())
    }
}
