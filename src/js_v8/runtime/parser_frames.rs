//! Starts the frames of a parsed document in the order the parser meets them.
//!
//! The document is parsed in one go, before any of its scripts run. A frame
//! after a script still has to wait for that script, because its page may use
//! what the script defines on `parent`.
use std::collections::BTreeSet;
use std::rc::Rc;

use super::NodeRegistry;
use crate::dom::{Node, NodePtr};
use crate::runner::scripts::is_classic_script_type;

/// What the parser would meet next, in tree order.
pub(in crate::js_v8) enum Step {
    Script(usize),
    Frame(u32),
}

fn key(node: &NodePtr) -> usize {
    Rc::as_ptr(node) as usize
}

/// Holds back every pending frame that follows a script of the document.
pub(super) fn hold(registry: &NodeRegistry, document: &NodePtr) {
    let mut waiting: BTreeSet<u32> = registry.pending_frames.borrow().iter().copied().collect();
    if waiting.is_empty() {
        return;
    }
    let mut steps = registry.parser_frames.borrow_mut();
    let mut stack = vec![document.clone()];
    while let Some(node) = stack.pop() {
        match &*node.borrow() {
            Node::Element(el) if el.tag_name == "script" => {
                if is_classic_script_type(el.attributes.get("type").map(String::as_str)) {
                    steps.push_back(Step::Script(key(&node)));
                }
            }
            Node::Element(el) => {
                if el.tag_name == "iframe"
                    && !steps.is_empty()
                    && let Some(id) = registry.node_id(&node)
                    && waiting.remove(&id)
                {
                    steps.push_back(Step::Frame(id));
                }
                stack.extend(el.children.iter().rev().cloned());
            }
            Node::Document { children, .. } => stack.extend(children.iter().rev().cloned()),
            _ => {}
        }
    }
    registry
        .pending_frames
        .borrow_mut()
        .retain(|id| waiting.contains(id));
}

/// The parser is about to run `script`: the frames before it can start.
pub(super) fn reached(registry: &NodeRegistry, script: &NodePtr) {
    let mut steps = registry.parser_frames.borrow_mut();
    let script = key(script);
    let Some(position) = steps
        .iter()
        .position(|step| matches!(step, Step::Script(key) if *key == script))
    else {
        return;
    };
    release(registry, steps.drain(..=position));
}

/// The parser has reached the end of the document.
pub(super) fn finished(registry: &NodeRegistry) {
    release(registry, registry.parser_frames.borrow_mut().drain(..));
}

fn release(registry: &NodeRegistry, steps: impl Iterator<Item = Step>) {
    let mut pending = registry.pending_frames.borrow_mut();
    pending.extend(steps.filter_map(|step| match step {
        Step::Frame(id) => Some(id),
        Step::Script(_) => None,
    }));
}

/// Script started this frame itself, by moving it or changing its source.
pub(super) fn forget(registry: &NodeRegistry, frame: u32) {
    registry
        .parser_frames
        .borrow_mut()
        .retain(|step| !matches!(step, Step::Frame(id) if *id == frame));
}
