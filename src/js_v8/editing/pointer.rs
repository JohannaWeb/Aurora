//! The mouse in text fields: a click puts the caret there, dragging selects.

use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::registry::NodeRegistry;

use super::actions::select;
use super::events::Scope;
use super::{field, is_password, is_text_control};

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
    registry.editing.dragged.replace(None);
    let focused = registry.focused.borrow().clone();
    let (Some(node), Some(render)) = (focused.filter(is_text_control), registry.render_document())
    else {
        return;
    };
    field::show(registry, &node);
    let ends = render
        .borrow_mut()
        .press_text_field(&node, point, clicks, extend);
    let Some(ends) = ends else { return };
    if is_password(&node) && clicks > 1 {
        // Not a word at a time, which would tell where they are.
        let end = field::with(registry, &node, |field| field.edit.text().len());
        return select(scope, registry, &node, 0, end);
    }
    registry.editing.dragged.replace(Some(node.clone()));
    select_shown(scope, registry, &node, ends);
}

/// The mouse moved to a point of the viewport with the button held.
pub(in crate::js_v8) fn drag(scope: Scope, registry: &Rc<NodeRegistry>, point: (f32, f32)) -> bool {
    let dragged = registry.editing.dragged.borrow().clone();
    let (Some(node), Some(render)) = (dragged, registry.render_document()) else {
        return false;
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
