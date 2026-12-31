use crate::dom::NodePtr;

use super::NodeRegistry;

impl NodeRegistry {
    /// Allocate a fresh MutationObserver id.
    pub(in crate::js_v8) fn alloc_observer_id(&self) -> u32 {
        let mut n = self.mo_next.borrow_mut();
        let id = *n;
        *n += 1;
        id
    }

    /// Release every `v8::Global` handle owned by this registry before the
    /// isolate is disposed during `V8Runtime::drop`.
    pub(in crate::js_v8) fn clear_v8_handles(&self) {
        self.frames.borrow_mut().clear();
        self.workers.borrow_mut().clear();
        self.wrappers.borrow_mut().clear();
        self.collections.borrow_mut().clear();
        self.templates.borrow_mut().clear();
        self.interface_prototypes.borrow_mut().clear();
        self.mo_observers.borrow_mut().clear();
        self.video_frame_callbacks.borrow_mut().clear();
        *self.all_collection.borrow_mut() = None;
        self.scoped_registries.borrow_mut().clear();
        self.ce_registry.clear_v8_handles();
    }

    /// Whether `document` is the page, and not a document that script made.
    pub(in crate::js_v8) fn is_page(&self, document: &NodePtr) -> bool {
        self.document
            .borrow()
            .as_ref()
            .is_none_or(|page| page == document)
    }

    pub(in crate::js_v8) fn register(&self, node: NodePtr) -> u32 {
        let key = node.address();
        if let Some(&existing) = self.reverse_nodes.borrow().get(&key) {
            return existing;
        }
        let mut next_id = self.next_id.borrow_mut();
        let id = *next_id;
        *next_id += 1;
        drop(next_id);
        self.nodes.borrow_mut().insert(id, node);
        self.reverse_nodes.borrow_mut().insert(key, id);
        id
    }

    pub(in crate::js_v8) fn lookup(&self, id: u32) -> Option<NodePtr> {
        self.nodes.borrow().get(&id).cloned()
    }

    pub(in crate::js_v8) fn lookup_js_wrapper<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
        id: u32,
    ) -> Option<v8::Local<'s, v8::Object>> {
        self.wrappers
            .borrow()
            .get(&id)
            .map(|wrapper| v8::Local::new(scope, wrapper))
    }

    pub(in crate::js_v8) fn store_js_wrapper(
        &self,
        scope: &mut v8::PinScope<'_, '_>,
        id: u32,
        object: v8::Local<v8::Object>,
    ) {
        self.wrappers
            .borrow_mut()
            .insert(id, v8::Global::new(scope, object));
    }

    pub(in crate::js_v8) fn node_id(&self, node: &NodePtr) -> Option<u32> {
        let key = node.address();
        self.reverse_nodes.borrow().get(&key).copied()
    }

    pub(in crate::js_v8) fn take_needs_reflow(&self) -> bool {
        let mut dirty = self.dirty.borrow_mut();
        let needs_reflow = dirty.style || dirty.layout;
        dirty.style = false;
        dirty.layout = false;
        needs_reflow
    }

    pub(in crate::js_v8) fn clear_dirty_bits(&self) {
        let mut dirty = self.dirty.borrow_mut();
        dirty.style = false;
        dirty.layout = false;
    }

    pub(in crate::js_v8) fn has_dirty_bits(&self) -> bool {
        let dirty = self.dirty.borrow();
        dirty.style || dirty.layout
    }

    pub(in crate::js_v8) fn mark_style_dirty(&self, _node: &NodePtr) {
        self.dirty.borrow_mut().style = true;
    }

    pub(in crate::js_v8) fn mark_layout_dirty(&self, _node: &NodePtr) {
        self.dirty.borrow_mut().layout = true;
    }
}
