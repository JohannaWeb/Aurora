//! Document state: encoding, content type, readiness, the running script,
//! visibility and the scrolling element.

use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::bindings::{DocumentStateMembers, Fallible};
use crate::js_v8::registry::NodeRegistry;

use super::{Dom, Scope, element_children};

impl DocumentStateMembers for Dom {
    /// Aurora renders every document in no-quirks mode.
    fn compat_mode(_: Scope, _: &Rc<NodeRegistry>, _: &NodePtr) -> Fallible<String> {
        Ok("CSS1Compat".into())
    }

    /// Aurora decodes every document as UTF-8.
    fn character_set(_: Scope, _: &Rc<NodeRegistry>, _: &NodePtr) -> Fallible<String> {
        Ok("UTF-8".into())
    }

    fn charset(_: Scope, _: &Rc<NodeRegistry>, _: &NodePtr) -> Fallible<String> {
        Ok("UTF-8".into())
    }

    fn input_encoding(_: Scope, _: &Rc<NodeRegistry>, _: &NodePtr) -> Fallible<String> {
        Ok("UTF-8".into())
    }

    fn content_type(_: Scope, _: &Rc<NodeRegistry>, _: &NodePtr) -> Fallible<String> {
        Ok("text/html".into())
    }

    /// Aurora sends no referrer yet, so none is exposed either.
    fn referrer(_: Scope, _: &Rc<NodeRegistry>, _: &NodePtr) -> Fallible<String> {
        Ok(String::new())
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#current-document-readiness>
    fn ready_state(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        if !registry.is_page(this) {
            return Ok("complete".into());
        }
        Ok(registry.ready_state.get().into())
    }

    fn current_script(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        let script = registry.current_script.borrow().clone();
        Ok(script.filter(|_| registry.is_page(this)))
    }

    /// The page is always shown, other documents never are.
    fn hidden(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(!registry.is_page(this))
    }

    fn visibility_state(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        let shown = registry.is_page(this);
        Ok(if shown { "visible" } else { "hidden" }.into())
    }

    /// Whether the window has the keyboard and the page, not the address
    /// bar, gets it. No window (a screenshot, headless) means no focus.
    fn has_focus(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<bool> {
        Ok(registry.system_focus.get() && registry.is_page(this))
    }

    /// In no-quirks mode, the root element.
    fn scrolling_element(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        Ok(element_children(this).next())
    }
}
