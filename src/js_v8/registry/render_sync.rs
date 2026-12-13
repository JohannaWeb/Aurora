use std::cell::RefCell;
use std::rc::Rc;

use crate::dom::{Node, NodePtr, ShadowTreeBackend};
use crate::render::SnapshotRebuildReason;

use super::NodeRegistry;

impl NodeRegistry {
    pub(in crate::js_v8) fn set_render_document(
        &self,
        render_document: Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>>,
    ) {
        let viewport = render_document
            .as_ref()
            .map(|doc| doc.borrow().viewport_css_size());
        self.last_viewport.set(viewport);
        if let Some(doc) = render_document.as_ref() {
            let scroll_y = self.scroll.get().1;
            if scroll_y != 0.0 {
                doc.borrow_mut().set_scroll_y(scroll_y);
            }
        }
        *self.render_document.borrow_mut() = render_document;
    }

    pub(in crate::js_v8) fn schedule_snapshot_rebuild_reason(&self, reason: SnapshotRebuildReason) {
        *self.snapshot_rebuild_reason.borrow_mut() = Some(reason);
    }

    pub(in crate::js_v8) fn take_snapshot_rebuild_reason(&self) -> Option<SnapshotRebuildReason> {
        self.snapshot_rebuild_reason.borrow_mut().take()
    }

    pub(in crate::js_v8) fn has_render_document(&self) -> bool {
        self.render_document.borrow().is_some()
    }

    pub(in crate::js_v8) fn has_render_mapping(&self, node: &NodePtr) -> bool {
        self.render_document
            .borrow()
            .as_ref()
            .cloned()
            .is_some_and(|render_document| {
                render_document
                    .borrow()
                    .blitz_node_id_for_dom(node)
                    .is_some()
            })
    }

    pub(in crate::js_v8) fn render_document(
        &self,
    ) -> Option<Rc<RefCell<crate::blitz_document::BlitzDocument>>> {
        self.render_document.borrow().clone()
    }

    /// Hit-test a viewport point against the Blitz layout, returning the
    /// deepest mapped DOM node at that point. Backs `document.elementFromPoint`.
    pub(in crate::js_v8) fn hit_test(&self, x: f32, y: f32) -> Option<NodePtr> {
        let render_document = self.render_document.borrow().as_ref().cloned()?;
        render_document.borrow().hit_test_viewport_point(x, y)
    }

    pub(in crate::js_v8) fn blitz_node_id(&self, node: &NodePtr) -> Option<blitz_dom::NodeId> {
        self.render_document
            .borrow()
            .as_ref()
            .and_then(|doc| doc.borrow().blitz_node_id_for_dom(node))
    }

    pub(in crate::js_v8) fn dom_node_for_blitz_id(
        &self,
        node_id: blitz_dom::NodeId,
    ) -> Option<NodePtr> {
        self.render_document
            .borrow()
            .as_ref()
            .and_then(|doc| doc.borrow().dom_node_for_blitz_id(node_id))
    }

    pub(in crate::js_v8) fn collect_by_tag_dom(
        &self,
        tag: &str,
        start: &NodePtr,
    ) -> Option<Vec<NodePtr>> {
        self.render_document
            .borrow()
            .as_ref()
            .and_then(|doc| doc.borrow().collect_by_tag_dom(tag, start))
    }

    #[allow(dead_code)]
    pub(in crate::js_v8) fn sync_append_child_to_render_document(
        &self,
        parent: &NodePtr,
        child: &NodePtr,
    ) -> bool {
        self.render_document
            .borrow()
            .as_ref()
            .cloned()
            .is_none_or(|render_document| {
                render_document
                    .borrow_mut()
                    .sync_append_child(parent, child)
            })
    }

    pub(in crate::js_v8) fn sync_insert_before_to_render_document(
        &self,
        parent: &NodePtr,
        new_child: &NodePtr,
        ref_child: Option<&NodePtr>,
    ) -> bool {
        self.render_document
            .borrow()
            .as_ref()
            .cloned()
            .is_none_or(|render_document| {
                render_document
                    .borrow_mut()
                    .sync_insert_before(parent, new_child, ref_child)
            })
    }

    pub(in crate::js_v8) fn sync_remove_child_from_render_document(&self, child: &NodePtr) -> bool {
        self.render_document
            .borrow()
            .as_ref()
            .cloned()
            .is_none_or(|render_document| render_document.borrow_mut().sync_remove_child(child))
    }

    #[allow(dead_code)]
    pub(in crate::js_v8) fn sync_replace_child_in_render_document(
        &self,
        parent: &NodePtr,
        new_child: &NodePtr,
        old_child: &NodePtr,
    ) -> bool {
        self.render_document
            .borrow()
            .as_ref()
            .cloned()
            .is_none_or(|render_document| {
                render_document
                    .borrow_mut()
                    .sync_replace_child(parent, new_child, old_child)
            })
    }

    pub(in crate::js_v8) fn sync_attribute_to_render_document(
        &self,
        node: &NodePtr,
        name: &str,
        value: &str,
    ) -> bool {
        if self.is_unmirrored_detached_node(node) {
            return true;
        }
        self.render_document
            .borrow()
            .as_ref()
            .cloned()
            .is_none_or(|render_document| {
                render_document
                    .borrow_mut()
                    .sync_set_attribute(node, name, value)
            })
    }

    pub(in crate::js_v8) fn sync_remove_attribute_from_render_document(
        &self,
        node: &NodePtr,
        name: &str,
    ) -> bool {
        if self.is_unmirrored_detached_node(node) {
            return true;
        }
        self.render_document
            .borrow()
            .as_ref()
            .cloned()
            .is_none_or(|render_document| {
                render_document
                    .borrow_mut()
                    .sync_remove_attribute(node, name)
            })
    }

    pub(in crate::js_v8) fn sync_text_to_render_document(
        &self,
        node: &NodePtr,
        text: &str,
    ) -> bool {
        if self.is_unmirrored_detached_node(node) {
            return true;
        }
        self.render_document
            .borrow()
            .as_ref()
            .cloned()
            .is_none_or(|render_document| render_document.borrow_mut().sync_text_node(node, text))
    }

    pub(in crate::js_v8) fn sync_shadow_root_to_render_document(
        &self,
        host: &NodePtr,
        shadow_root: &NodePtr,
        mode: &str,
    ) -> bool {
        if self.is_unmirrored_detached_node(host) {
            return true;
        }
        self.render_document
            .borrow()
            .as_ref()
            .cloned()
            .is_none_or(|render_document| {
                render_document
                    .borrow_mut()
                    .sync_attach_shadow_root(host, shadow_root, mode)
            })
    }

    fn is_unmirrored_detached_node(&self, node: &NodePtr) -> bool {
        // Detached templates acquire a render mapping when inserted. Their
        // local mutations must still succeed and notify MutationObservers.
        !self.has_render_mapping(node)
            && self.document.borrow().as_ref().is_some_and(|document| {
                !crate::js_v8::tree::mutation::is_connected_to(document, node)
            })
    }

    pub(in crate::js_v8) fn sync_children_to_render_document(&self, parent: &NodePtr) -> bool {
        let backend = crate::dom::SyntheticShadowTreeBackend;
        if let Some(root) = backend.nearest_shadow_root(parent)
            && let Some(host) = backend.host_for_shadow_root(&root)
        {
            backend.distribute_slots(&host);
        }
        // Slots are flattened by the renderer, so rebuild their containing tree.
        let mut target = parent.clone();
        while matches!(&*target.borrow(), Node::Element(el) if el.tag_name == "slot") {
            let Some(ancestor) = crate::dom::parent_ptr(&target) else {
                return true;
            };
            target = ancestor;
        }
        if !self.has_render_mapping(&target) {
            return true;
        }
        self.render_document
            .borrow()
            .as_ref()
            .cloned()
            .is_none_or(|render_document| {
                render_document.borrow_mut().sync_replace_children(&target)
            })
    }
}
