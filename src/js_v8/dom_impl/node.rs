use std::rc::Rc;

use crate::dom::{Node, NodePtr};
use crate::js_v8::attr_nodes;
use crate::js_v8::bindings::{Fallible, GetRootNodeOptions, NodeMembers};
use crate::js_v8::collections::{Collection, View};
use crate::js_v8::node_create::{
    call_global_hook, child_nodes_of, create_js_node, is_document_fragment, node_name, node_type,
    parent_of, sibling_of,
};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::{mutation, navigation};

use super::namespaces::{locate, locate_prefix};
use super::tree_helpers::{insert, nodes_equal, normalize_children};
use super::{Dom, Scope, document};

const ATTRIBUTE_NODE: i32 = 2;
const DOCUMENT_NODE: i32 = 9;

impl NodeMembers for Dom {
    /// <https://dom.spec.whatwg.org/#dom-node-nodetype>
    fn node_type(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<u16> {
        Ok(node_type(this) as u16)
    }

    /// <https://dom.spec.whatwg.org/#dom-node-nodename>
    fn node_name(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(node_name(this))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-isconnected>
    fn is_connected(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(mutation::is_connected_to(&document(registry, this), this))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-baseuri>
    fn base_uri(scope: Scope, _: &Rc<NodeRegistry>, _: &NodePtr) -> Fallible<String> {
        Ok(super::hyperlink::document_base_url(scope).map_or_else(String::new, String::from))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-ownerdocument>: null for a document.
    fn owner_document(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        let document = document(registry, this);
        Ok(
            (!Rc::ptr_eq(&document, this) && !matches!(&*this.borrow(), Node::Document { .. }))
                .then_some(document),
        )
    }

    /// <https://dom.spec.whatwg.org/#dom-node-parentnode>
    fn parent_node(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        Ok(parent_of(this))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-parentelement>
    fn parent_element(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        Ok(parent_of(this).filter(|p| node_type(p) == 1))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-childnodes>
    fn child_nodes(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Collection> {
        Ok(Collection::live(View::ChildNodes, this))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-textcontent>: null for a document.
    fn text_content(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<String>> {
        Ok((node_type(this) != DOCUMENT_NODE).then(|| mutation::collect_text(this)))
    }

    fn set_text_content(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: Option<String>,
    ) -> Fallible<()> {
        let text = value.unwrap_or_default();
        if node_type(this) == ATTRIBUTE_NODE {
            attr_nodes::set_value(registry, this, text);
            return Ok(());
        }
        mutation::apply_dom_mutation(
            registry,
            mutation::DomMutation::SetTextContent { node: this, text },
        );
        registry.mark_layout_dirty(this);
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-node-firstchild>
    fn first_child(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        Ok(navigation::first_child(this, false))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-lastchild>
    fn last_child(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        Ok(navigation::last_child(this, false))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-previoussibling>
    fn previous_sibling(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        Ok(sibling_of(this, -1, false))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-nextsibling>
    fn next_sibling(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<NodePtr>> {
        Ok(sibling_of(this, 1, false))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-contains>
    fn contains(
        _: &mut v8::PinScope<'_, '_>,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        other: Option<NodePtr>,
    ) -> Fallible<bool> {
        Ok(other.is_some_and(|other| mutation::is_inclusive_ancestor(this, &other)))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-normalize>: in every
    /// descendant run of adjacent text nodes, the first takes the run's
    /// joined data and the rest are removed; empty text nodes are removed.
    /// Template contents and shadow trees are not descendants.
    fn normalize(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<()> {
        normalize_children(registry, this);
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-node-clonenode>
    fn clone_node(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        subtree: bool,
    ) -> Fallible<NodePtr> {
        let clone = mutation::clone_node(this, subtree);
        if is_document_fragment(&clone) {
            let wrapper = create_js_node(scope, clone.clone(), registry, &document(registry, this));
            call_global_hook(scope, "__aurora_track_fragment__", wrapper);
        }
        Ok(clone)
    }

    /// <https://dom.spec.whatwg.org/#dom-node-haschildnodes>
    fn has_child_nodes(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(!child_nodes_of(this).is_empty())
    }

    /// <https://dom.spec.whatwg.org/#dom-node-getrootnode>: the root of the
    /// node's tree, or with `composed`, of its shadow-including tree (a
    /// shadow root's host continues the walk).
    fn get_root_node(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        options: GetRootNodeOptions,
    ) -> Fallible<NodePtr> {
        use crate::dom::ShadowTreeBackend;
        let mut root = this.clone();
        loop {
            while let Some(parent) = parent_of(&root) {
                root = parent;
            }
            match crate::dom::SyntheticShadowTreeBackend.host_for_shadow_root(&root) {
                Some(host) if options.composed => root = host,
                _ => return Ok(root),
            }
        }
    }

    /// <https://dom.spec.whatwg.org/#dom-node-nodevalue>: the data of text
    /// and comment nodes, an attribute's value, null for every other node.
    fn node_value(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Option<String>> {
        Ok(match &*this.borrow() {
            Node::Text(text) | Node::Comment(text) => Some(text.content.clone()),
            Node::Attr(attr) => Some(attr.attribute().value().to_string()),
            _ => None,
        })
    }

    /// Setting it replaces a text or comment node's data or an attribute's
    /// value (null as `""`) and does nothing on other nodes.
    fn set_node_value(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: Option<String>,
    ) -> Fallible<()> {
        let text = value.unwrap_or_default();
        if node_type(this) == ATTRIBUTE_NODE {
            attr_nodes::set_value(registry, this, text);
        } else if matches!(&*this.borrow(), Node::Text(_) | Node::Comment(_)) {
            mutation::apply_dom_mutation(
                registry,
                mutation::DomMutation::SetTextContent { node: this, text },
            );
            registry.mark_layout_dirty(this);
        }
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-node-isequalnode>
    fn is_equal_node(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        other: Option<NodePtr>,
    ) -> Fallible<bool> {
        Ok(other.is_some_and(|other| nodes_equal(this, &other)))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-comparedocumentposition>
    fn compare_document_position(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        other: NodePtr,
    ) -> Fallible<u16> {
        Ok(super::position::compare(this, &other))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-issamenode>
    fn is_same_node(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        other: Option<NodePtr>,
    ) -> Fallible<bool> {
        Ok(other.is_some_and(|other| Rc::ptr_eq(this, &other)))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-lookupprefix>
    fn lookup_prefix(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        namespace: Option<String>,
    ) -> Fallible<Option<String>> {
        let namespace = namespace.filter(|namespace| !namespace.is_empty());
        Ok(namespace.and_then(|namespace| locate_prefix(this, &namespace)))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-lookupnamespaceuri>
    fn lookup_namespace_uri(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        prefix: Option<String>,
    ) -> Fallible<Option<String>> {
        let prefix = prefix.filter(|prefix| !prefix.is_empty());
        Ok(locate(this, prefix.as_deref()))
    }

    /// <https://dom.spec.whatwg.org/#dom-node-isdefaultnamespace>
    fn is_default_namespace(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        namespace: Option<String>,
    ) -> Fallible<bool> {
        let namespace = namespace.filter(|namespace| !namespace.is_empty());
        Ok(locate(this, None) == namespace)
    }

    /// <https://dom.spec.whatwg.org/#dom-node-insertbefore>
    fn insert_before(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        node: NodePtr,
        child: Option<NodePtr>,
    ) -> Fallible<NodePtr> {
        insert(scope, registry, this, &node, |parent, node| {
            mutation::DomMutation::InsertBefore {
                parent,
                new_child: node,
                ref_child: child.as_ref(),
            }
        })?;
        Ok(node)
    }

    /// <https://dom.spec.whatwg.org/#dom-node-appendchild>
    fn append_child(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        node: NodePtr,
    ) -> Fallible<NodePtr> {
        insert(scope, registry, this, &node, |parent, child| {
            mutation::DomMutation::AppendChild { parent, child }
        })?;
        Ok(node)
    }

    /// <https://dom.spec.whatwg.org/#dom-node-replacechild>
    fn replace_child(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        node: NodePtr,
        child: NodePtr,
    ) -> Fallible<NodePtr> {
        insert(scope, registry, this, &node, |parent, node| {
            mutation::DomMutation::ReplaceChild {
                parent,
                new_child: node,
                old_child: &child,
            }
        })?;
        Ok(child)
    }

    /// <https://dom.spec.whatwg.org/#dom-node-removechild>
    fn remove_child(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        child: NodePtr,
    ) -> Fallible<NodePtr> {
        mutation::apply_dom_mutation(
            registry,
            mutation::DomMutation::RemoveChild {
                parent: this,
                child: &child,
            },
        );
        Ok(child)
    }
}
