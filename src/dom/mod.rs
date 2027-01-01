//! DOM node model.
//!
//! Public API: node types plus constructors and tree operations.

mod attributes;
pub(crate) mod change;
mod display;
pub(crate) mod edit;
mod moves;
mod node;
mod read;
#[cfg(any(feature = "v8", test))]
mod serialize_html;
mod shadow;
mod store;
#[cfg(test)]
mod tests_moves;
#[cfg(test)]
mod tests_store;
mod version;

pub use attributes::{AttrNode, Attribute, AttributeExt, AttributeList, Attributes, attribute};
pub(crate) use attributes::{may_be_named, qualified_name};
pub use blitz_dom::node::DoctypeData;
pub use node::{DocumentMode, Node, NodePtr};
pub(crate) use read::NodeKind;
#[cfg(any(feature = "v8", test))]
pub(crate) use serialize_html::serialize_outer_html;
pub(crate) use version::version;
