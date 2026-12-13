use std::cell::RefCell;
use std::rc::Rc;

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

    pub(in crate::js_v8) fn add_event_listener(
        &self,
        node_id: u32,
        event_type: String,
        callback: v8::Global<v8::Function>,
    ) {
        let mut listeners = self.listeners.borrow_mut();
        listeners
            .entry(node_id)
            .or_default()
            .entry(event_type)
            .or_default()
            .push(callback);
    }

    pub(in crate::js_v8) fn get_listeners(
        &self,
        node_id: u32,
        event_type: &str,
    ) -> Vec<v8::Global<v8::Function>> {
        let listeners = self.listeners.borrow();
        listeners
            .get(&node_id)
            .and_then(|l| l.get(event_type))
            .cloned()
            .unwrap_or_default()
    }

    pub(in crate::js_v8) fn set_shared_state(
        &self,
        layout_tree: Rc<RefCell<crate::layout::LayoutTree>>,
        stylesheet: Rc<RefCell<crate::css::Stylesheet>>,
        viewport: Rc<RefCell<crate::layout::ViewportSize>>,
        document: NodePtr,
    ) {
        *self.layout_tree.borrow_mut() = Some(layout_tree);
        *self.stylesheet.borrow_mut() = Some(stylesheet);
        *self.viewport.borrow_mut() = Some(viewport);
        *self.document.borrow_mut() = Some(document);
    }

    /// Release every `v8::Global` handle owned by this registry before the
    /// isolate is disposed during `V8Runtime::drop`.
    pub(in crate::js_v8) fn clear_v8_handles(&self) {
        self.wrappers.borrow_mut().clear();
        self.templates.borrow_mut().clear();
        self.interface_prototypes.borrow_mut().clear();
        self.listeners.borrow_mut().clear();
        self.mo_observers.borrow_mut().clear();
        *self.all_collection.borrow_mut() = None;
        self.ce_registry.clear_v8_handles();
    }

    pub(in crate::js_v8) fn register(&self, node: NodePtr) -> u32 {
        let key = Rc::as_ptr(&node) as usize;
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

    pub(in crate::js_v8) fn registered_nodes(&self) -> Vec<NodePtr> {
        self.nodes.borrow().values().cloned().collect()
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

    #[allow(dead_code)]
    pub(in crate::js_v8) fn node_id(&self, node: &NodePtr) -> Option<u32> {
        let key = Rc::as_ptr(node) as usize;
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
