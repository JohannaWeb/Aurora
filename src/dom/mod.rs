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
mod shadow;
#[cfg(test)]
mod tests_moves;
mod version;

pub use attributes::{AttrNode, Attribute, AttributeExt, AttributeList, Attributes, attribute};
pub(crate) use attributes::{may_be_named, qualified_name};
pub use blitz_dom::node::DoctypeData;
pub use node::{DocumentMode, Node, NodePtr};
use node::{clear_parent, parent_ptr, set_parent};
pub(crate) use read::NodeKind;
#[cfg(any(feature = "v8", test))]
pub(crate) use serialize_html::serialize_outer_html;
pub(crate) use version::version;
