//! The selection in a text field as script sees it, in UTF-16 code units.
//! <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#textFieldSelection>

use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::bindings::{Error, Fallible};
use crate::js_v8::registry::NodeRegistry;
use crate::text_edit::{TextEdit, byte_offset, utf16_offset};

use super::events::{Scope, selection_changed};
use super::field::{self, Direction};

/// Script can't see the selection in number and e-mail fields.
fn applies(node: &NodePtr) -> bool {
    let kind = node.attribute("type").unwrap_or_default();
    super::is_text_control(node)
        && (node.is_tag("textarea")
            || !["number", "email"].contains(&kind.to_ascii_lowercase().as_str()))
}

fn check(node: &NodePtr) -> Fallible<()> {
    if applies(node) {
        return Ok(());
    }
    Err(Error::Dom {
        name: "InvalidStateError",
        message: "The input element's type does not support selection.".into(),
    })
}

fn direction(name: &str) -> Direction {
    match name {
        "forward" => Direction::Forward,
        "backward" => Direction::Backward,
        _ => Direction::None,
    }
}

fn get(registry: &NodeRegistry, node: &NodePtr) -> (u32, u32, Direction) {
    field::with(registry, node, |field| {
        let (start, end, direction) = field.selection();
        let units = |offset| utf16_offset(field.edit.text(), offset) as u32;
        (units(start), units(end), direction)
    })
}

pub(in crate::js_v8) fn start(registry: &NodeRegistry, node: &NodePtr) -> Option<u32> {
    applies(node).then(|| get(registry, node).0)
}

pub(in crate::js_v8) fn end(registry: &NodeRegistry, node: &NodePtr) -> Option<u32> {
    applies(node).then(|| get(registry, node).1)
}

pub(in crate::js_v8) fn direction_name(registry: &NodeRegistry, node: &NodePtr) -> Option<String> {
    let name = match applies(node).then(|| get(registry, node).2)? {
        Direction::None => "none",
        Direction::Forward => "forward",
        Direction::Backward => "backward",
    };
    Some(name.into())
}

pub(in crate::js_v8) fn set_start(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    start: Option<u32>,
) -> Fallible<()> {
    check(node)?;
    let (_, end, direction) = get(registry, node);
    let start = start.unwrap_or(0);
    set(scope, registry, node, (start, end.max(start)), direction);
    Ok(())
}

pub(in crate::js_v8) fn set_end(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    end: Option<u32>,
) -> Fallible<()> {
    check(node)?;
    let (start, _, direction) = get(registry, node);
    set(scope, registry, node, (start, end.unwrap_or(0)), direction);
    Ok(())
}

pub(in crate::js_v8) fn set_direction(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    name: Option<String>,
) -> Fallible<()> {
    check(node)?;
    let (start, end, _) = get(registry, node);
    let direction = direction(&name.unwrap_or_default());
    set(scope, registry, node, (start, end), direction);
    Ok(())
}

pub(in crate::js_v8) fn set_range(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    (start, end): (Option<u32>, Option<u32>),
    name: Option<String>,
) -> Fallible<()> {
    check(node)?;
    let range = (start.unwrap_or(0), end.unwrap_or(0));
    let direction = direction(&name.unwrap_or_default());
    set(scope, registry, node, range, direction);
    Ok(())
}

/// `select()`: everything, in any field with text.
pub(in crate::js_v8) fn select_all(scope: Scope, registry: &Rc<NodeRegistry>, node: &NodePtr) {
    if super::is_text_control(node) {
        set(scope, registry, node, (0, u32::MAX), Direction::None);
    }
}

/// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#set-the-selection-range>
fn set(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    (start, end): (u32, u32),
    direction: Direction,
) {
    let changed = field::with(registry, node, |field| {
        let before = field.selection();
        let text = field.edit.text();
        let end = byte_offset(text, end as usize);
        let start = byte_offset(text, start as usize).min(end);
        field.select_range(start, end, direction);
        before != field.selection()
    });
    if changed {
        field::show(registry, node);
        selection_changed(scope, registry, node, true);
    }
}

/// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#dom-textarea/input-setrangetext>
pub(in crate::js_v8) fn set_range_text(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    replacement: &str,
    range: (Option<u32>, Option<u32>),
    mode: &str,
) -> Fallible<()> {
    if !["select", "start", "end", "preserve"].contains(&mode) {
        return Err(Error::Type(format!(
            "The provided value '{mode}' is not a valid enum value of type SelectionMode."
        )));
    }
    let selection = get(registry, node);
    let (start, end) = match range {
        (None, None) => (selection.0, selection.1),
        (Some(start), Some(end)) => (start, end),
        _ => {
            return Err(Error::Type(
                "The arguments don't fit setRangeText().".into(),
            ));
        }
    };
    check(node)?;
    if start > end {
        return Err(Error::Dom {
            name: "IndexSizeError",
            message: format!("The start index ({start}) is after the end index ({end})."),
        });
    }
    let changed = field::with(registry, node, |field| {
        let text = field.edit.text();
        let length = utf16_offset(text, text.len()) as u32;
        let (start, end) = (start.min(length), end.min(length));
        let bytes = byte_offset(text, start as usize)..byte_offset(text, end as usize);
        let mut text = text.to_owned();
        text.replace_range(bytes, replacement);
        let added = utf16_offset(replacement, replacement.len()) as u32;
        let new_end = start + added;
        // An end of the selection behind the replaced text moves with it, and
        // one inside goes to the edge that `inside` says.
        let kept = |at: u32, inside: u32| match at {
            _ if at > end => at - (end - start) + added,
            _ if at > start => inside,
            _ => at,
        };
        let (from, to) = match mode {
            "select" => (start, new_end),
            "start" => (start, start),
            "end" => (new_end, new_end),
            _ => (kept(selection.0, start), kept(selection.1, new_end)),
        };
        let from_to = [from, to].map(|units| byte_offset(&text, units as usize));
        field.edit = TextEdit::new(text);
        field.select_range(from_to[0], from_to[1], Direction::None);
        field.dirty = true;
        field.history = Default::default();
        (from, to, Direction::None) != selection
    });
    field::show(registry, node);
    registry.mark_layout_dirty(node);
    if changed {
        selection_changed(scope, registry, node, true);
    }
    Ok(())
}
