//! Selector matching and inline styles for script. Blitz and Stylo do the
//! page's styles.

mod ast;
mod inline_style;
pub mod selectors_impl;

#[cfg(test)]
mod tests;

pub use ast::ElementData;
pub use inline_style::parse_style_text;
