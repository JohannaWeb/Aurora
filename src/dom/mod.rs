//! DOM node model.
//!
//! Public API: node types plus constructors and tree operations.

mod attributes;
pub(crate) mod change;
mod display;
pub(crate) mod edit;
mod node;
mod read;
#[cfg(any(feature = "v8", test))]
mod serialize_html;
pub mod shadow;
#[cfg(test)]
mod tests_moves;
mod version;

pub(crate) use attributes::may_be_named;
pub use attributes::{AttrNode, Attribute, Attributes};
pub use node::{
    DocumentMode, Node, NodePtr, clear_parent, parent_ptr, reparent_subtree, set_parent,
};
pub(crate) use read::NodeKind;
#[cfg(any(feature = "v8", test))]
pub(crate) use serialize_html::serialize_outer_html;
pub use shadow::{ShadowTreeBackend, SyntheticShadowTreeBackend};
pub(crate) use version::version;

/// Serialize an SVG DOM node back to an SVG markup string.
/// Used by the painter to render inline `<svg>` elements via usvg.
#[allow(dead_code)]
pub fn serialize_svg_node(node: &NodePtr) -> String {
    let mut out = String::new();
    serialize_node(node, &mut out);
    out
}

#[allow(dead_code)]
fn serialize_node(node: &NodePtr, out: &mut String) {
    match &*node.borrow() {
        Node::Element(el) => {
            out.push('<');
            out.push_str(&el.tag_name);
            for (name, value) in &el.attributes {
                out.push(' ');
                out.push_str(name);
                out.push_str("=\"");
                out.push_str(&html_escape(value));
                out.push('"');
            }
            if el.children.is_empty() {
                out.push_str("/>");
            } else {
                out.push('>');
                for child in &el.children {
                    serialize_node(child, out);
                }
                out.push_str("</");
                out.push_str(&el.tag_name);
                out.push('>');
            }
        }
        Node::Text(text) => {
            out.push_str(&html_escape(&text.content));
        }
        // Comments never contribute to SVG markup handed to usvg.
        Node::Comment(_) | Node::Attr(_) => {}
        Node::Document { children, .. } => {
            for child in children {
                serialize_node(child, out);
            }
        }
    }
}

#[allow(dead_code)]
fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
