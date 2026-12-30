//! The mouse in text: a click in a text field puts the caret there, dragging
//! selects, there and in the page.

use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::registry::NodeRegistry;

use super::actions::select;
use super::events::Scope;
use super::{Dragged, field, is_password, is_text_control};

/// The button went down at a point of the viewport, the `clicks`th time in a
/// row there, and the focus went where it belongs. With `extend` (Shift) the
/// selection grows to there.
pub(in crate::js_v8) fn press(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    point: (f32, f32),
    clicks: u32,
    extend: bool,
) {
    registry.editing.dragged.replace(Dragged::Nothing);
    let Some(render) = registry.render_document() else {
        return;
    };
    let focused = registry.focused.borrow().clone();
    let pressed = focused.filter(is_text_control).and_then(|node| {
        field::show(registry, &node);
        let mut render = render.borrow_mut();
        let ends = render.press_text_field(&node, point, clicks, extend)?;
        render.clear_page_selection();
        Some((node, ends))
    });
    let Some((node, ends)) = pressed else {
        if render.borrow_mut().press_page_text(point, clicks, extend) {
            registry.editing.dragged.replace(Dragged::Page);
        }
        return;
    };
    if is_password(&node) && clicks > 1 {
        // Not a word at a time, which would tell where they are.
        let end = field::with(registry, &node, |field| field.edit.text().len());
        return select(scope, registry, &node, 0, end);
    }
    registry
        .editing
        .dragged
        .replace(Dragged::Field(node.clone()));
    select_shown(scope, registry, &node, ends);
}

/// The mouse moved to a point of the viewport with the button held.
pub(in crate::js_v8) fn drag(scope: Scope, registry: &Rc<NodeRegistry>, point: (f32, f32)) -> bool {
    let dragged = registry.editing.dragged.borrow().clone();
    let Some(render) = registry.render_document() else {
        return false;
    };
    let node = match dragged {
        Dragged::Nothing => return false,
        Dragged::Page => return render.borrow_mut().drag_page_text(point),
        Dragged::Field(node) => node,
    };
    let ends = render.borrow_mut().drag_in_text_field(&node, point);
    if let Some(ends) = ends {
        select_shown(scope, registry, &node, ends);
    }
    ends.is_some()
}

fn select_shown(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    (anchor, focus): (usize, usize),
) {
    let (anchor, focus) = field::with(registry, node, |field| {
        let text = field.edit.text();
        (
            field::unmasked_offset(node, text, anchor),
            field::unmasked_offset(node, text, focus),
        )
    });
    select(scope, registry, node, anchor, focus);
}
