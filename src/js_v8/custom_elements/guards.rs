use std::rc::Rc;

use crate::js_v8::registry::NodeRegistry;

/// A RAII guard that manages pushing and popping the custom element reactions stack
/// for a `[CEReactions]` boundary.
pub(crate) struct CeReactionsGuard<'a, 's, 'p> {
    scope: *mut v8::PinScope<'s, 'p>,
    registry: &'a Rc<NodeRegistry>,
}

impl<'a, 's, 'p> CeReactionsGuard<'a, 's, 'p> {
    pub(crate) fn new(scope: &mut v8::PinScope<'s, 'p>, registry: &'a Rc<NodeRegistry>) -> Self {
        registry.ce_registry.push_reactions_stack();
        Self { scope, registry }
    }
}

impl<'a, 's, 'p> Drop for CeReactionsGuard<'a, 's, 'p> {
    fn drop(&mut self) {
        // SAFETY: the guard is created from a live `&mut PinScope` and is
        // dropped before that scope goes out of scope. The raw pointer lets the
        // caller continue using `scope` for the rest of the JS callback while
        // still restoring the CEReactions stack at the boundary end.
        let scope = unsafe { &mut *self.scope };
        crate::js_v8::runtime::frames::activate_pending(scope, self.registry);
        crate::js_v8::media_element::run_pending(scope, self.registry);
        self.registry
            .ce_registry
            .pop_and_restore_reactions_stack(scope, self.registry);
    }
}
