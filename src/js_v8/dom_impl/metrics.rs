//! CSSOM View's box metrics on `Element.prototype` and
//! `HTMLElement.prototype`, read from Blitz/Stylo layout.
//! <https://drafts.csswg.org/cssom-view/#extension-to-the-element-interface>

use std::rc::Rc;

use crate::dom::{Node, NodePtr};
use crate::js_v8::bindings::{
    ElementCSSOMViewMembers, ElementPointerCaptureMembers, Fallible, HTMLElementMembers,
};
use crate::js_v8::node_create::layout_metric;
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation;

use super::{Dom, Scope, document};

/// The viewport size layout falls back to before there is a render document.
const DEFAULT_VIEWPORT: (f32, f32) = (1200.0, 800.0);

/// The metric `name` of `this`, rounded to a `long` as CSSOM View does.
///
/// An autonomous custom element that layout has not sized yet (a collapsed
/// or unmapped host) borrows its parent's width and the viewport's height
/// while it is connected, so components that measure themselves during
/// boot see a usable size.
pub(super) fn metric(registry: &Rc<NodeRegistry>, this: &NodePtr, name: &str) -> i32 {
    let value = layout_metric(registry, this, name);
    let value = if value == 0.0 && is_unsized_custom_element(registry, this) {
        fallback(registry, this, name)
    } else {
        value
    };
    value.round() as i32
}

fn is_unsized_custom_element(registry: &Rc<NodeRegistry>, this: &NodePtr) -> bool {
    matches!(&*this.borrow(), Node::Element(el) if el.tag_name.contains('-'))
        && mutation::is_connected_to(&document(registry, this), this)
}

fn fallback(registry: &Rc<NodeRegistry>, this: &NodePtr, name: &str) -> f64 {
    let viewport = registry.viewport_size().unwrap_or(DEFAULT_VIEWPORT);
    match name {
        "clientWidth" | "offsetWidth" | "scrollWidth" => {
            let parent = crate::dom::parent_ptr(this)
                .filter(|parent| matches!(&*parent.borrow(), Node::Element(_)));
            let parent_width = parent.map_or(0, |parent| {
                let client = metric(registry, &parent, "clientWidth");
                if client > 0 {
                    client
                } else {
                    metric(registry, &parent, "offsetWidth")
                }
            });
            if parent_width > 0 {
                f64::from(parent_width)
            } else {
                f64::from(viewport.0)
            }
        }
        "clientHeight" | "offsetHeight" | "scrollHeight" => f64::from(viewport.1),
        _ => 0.0,
    }
}

/// `scrollTop`/`scrollLeft`: the viewport's position for the root element.
/// Aurora scrolls no other box, and a box that is not a scroll container
/// reports 0.
pub(super) fn scroll_offset(registry: &Rc<NodeRegistry>, this: &NodePtr, vertical: bool) -> f64 {
    if !is_root(registry, this) {
        return 0.0;
    }
    let (x, y) = registry.scroll_position();
    if vertical { y } else { x }
}

/// Setting the root element's `scrollTop` scrolls the viewport.
pub(super) fn set_scroll_offset(
    registry: &Rc<NodeRegistry>,
    this: &NodePtr,
    vertical: bool,
    value: f64,
) {
    if vertical && is_root(registry, this) {
        let (x, _) = registry.scroll_position();
        registry.scroll_viewport_to(x, value);
    }
}

/// `scroll()`, `scrollTo()` and `scrollBy()` do nothing yet, as the
/// script stubs they replace did. Scrolling the viewport from the root
/// element is a behaviour change of its own.
pub(super) fn scroll_element(
    _: &Rc<NodeRegistry>,
    _: &NodePtr,
    _: (f64, f64),
    _relative: bool,
) -> Fallible<()> {
    Ok(())
}

fn is_root(registry: &Rc<NodeRegistry>, this: &NodePtr) -> bool {
    crate::dom::parent_ptr(this)
        .is_some_and(|parent| Rc::ptr_eq(&parent, &document(registry, this)))
}

impl HTMLElementMembers for Dom {
    fn offset_top(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metric(registry, this, "offsetTop"))
    }

    fn offset_left(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metric(registry, this, "offsetLeft"))
    }

    fn offset_width(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metric(registry, this, "offsetWidth"))
    }

    fn offset_height(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metric(registry, this, "offsetHeight"))
    }
}

impl ElementCSSOMViewMembers for Dom {
    fn scroll_into_view(
        _: Scope,
        _: &Rc<NodeRegistry>,
        _: &NodePtr,
        _: Option<bool>,
    ) -> Fallible<()> {
        Ok(())
    }

    fn scroll(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        x: f64,
        y: f64,
    ) -> Fallible<()> {
        scroll_element(registry, this, (x, y), false)
    }

    fn scroll_to(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        x: f64,
        y: f64,
    ) -> Fallible<()> {
        scroll_element(registry, this, (x, y), false)
    }

    fn scroll_by(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        x: f64,
        y: f64,
    ) -> Fallible<()> {
        scroll_element(registry, this, (x, y), true)
    }

    fn scroll_top(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<f64> {
        Ok(scroll_offset(registry, this, true))
    }

    fn set_scroll_top(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: f64,
    ) -> Fallible<()> {
        set_scroll_offset(registry, this, true, value);
        Ok(())
    }

    fn scroll_left(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<f64> {
        Ok(scroll_offset(registry, this, false))
    }

    fn set_scroll_left(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: f64,
    ) -> Fallible<()> {
        set_scroll_offset(registry, this, false, value);
        Ok(())
    }

    fn scroll_width(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metric(registry, this, "scrollWidth"))
    }

    fn scroll_height(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metric(registry, this, "scrollHeight"))
    }

    fn client_width(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metric(registry, this, "clientWidth"))
    }

    fn client_height(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        Ok(metric(registry, this, "clientHeight"))
    }
}

impl ElementPointerCaptureMembers for Dom {
    /// Aurora has no pointer capture yet: capturing is a no-op and nothing
    /// is ever captured.
    fn set_pointer_capture(_: Scope, _: &Rc<NodeRegistry>, _: &NodePtr, _: i32) -> Fallible<()> {
        Ok(())
    }

    fn release_pointer_capture(
        _: Scope,
        _: &Rc<NodeRegistry>,
        _: &NodePtr,
        _: i32,
    ) -> Fallible<()> {
        Ok(())
    }

    fn has_pointer_capture(_: Scope, _: &Rc<NodeRegistry>, _: &NodePtr, _: i32) -> Fallible<bool> {
        Ok(false)
    }
}
