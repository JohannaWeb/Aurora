//! Inline styles for script. Blitz and Stylo do the page's styles.

mod inline_style;

#[cfg(test)]
mod tests;

pub use inline_style::parse_style_text;
