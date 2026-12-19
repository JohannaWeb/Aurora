//! Sandbox restrictions inherited by an iframe document.
use crate::dom::{Node, NodePtr};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::js_v8) struct FramePolicy {
    pub opaque_origin: bool,
    pub scripts_allowed: bool,
}

impl Default for FramePolicy {
    fn default() -> Self {
        Self {
            opaque_origin: false,
            scripts_allowed: true,
        }
    }
}

impl FramePolicy {
    pub(super) fn for_element(self, node: &NodePtr) -> Self {
        let borrowed = node.borrow();
        let Node::Element(el) = &*borrowed else {
            return self;
        };
        let Some(sandbox) = el.attributes.get("sandbox") else {
            return self;
        };
        let permits = |name| {
            sandbox
                .split_ascii_whitespace()
                .any(|token| token.eq_ignore_ascii_case(name))
        };
        Self {
            opaque_origin: self.opaque_origin || !permits("allow-same-origin"),
            scripts_allowed: self.scripts_allowed && permits("allow-scripts"),
        }
    }
}
