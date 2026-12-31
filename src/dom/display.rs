use std::fmt::{self, Display, Formatter};

use super::{AttributeExt, Node, NodePtr};

impl Node {
    fn fmt_with_indent(&self, f: &mut Formatter<'_>, depth: usize) -> fmt::Result {
        let indent = "  ".repeat(depth);

        match self {
            Node::Document { children, .. } => {
                writeln!(f, "{indent}#document")?;
                for child in children {
                    child.borrow().fmt_with_indent(f, depth + 1)?;
                }
                Ok(())
            }
            Node::Fragment(fragment) => {
                writeln!(f, "{indent}#document-fragment")?;
                for child in &fragment.children {
                    child.borrow().fmt_with_indent(f, depth + 1)?;
                }
                Ok(())
            }
            Node::Element(element) => {
                write!(f, "{indent}<{}", element.name.local)?;
                for attribute in element.attributes.iter() {
                    let (name, value) = (attribute.qualified_name(), &attribute.value);
                    write!(f, " {name}=\"{value}\"")?;
                }
                writeln!(f, ">")?;
                for child in &element.children {
                    child.borrow().fmt_with_indent(f, depth + 1)?;
                }
                Ok(())
            }
            Node::Text(text) => writeln!(f, "{indent}\"{}\"", text.content),
            Node::Comment(text) => writeln!(f, "{indent}<!--{}-->", text.content),
            Node::Doctype(doctype) => writeln!(f, "{indent}<!DOCTYPE {}>", doctype.data.name),
            Node::Attr(attr) => {
                let attribute = attr.attribute();
                writeln!(
                    f,
                    "{indent}{}={:?}",
                    attribute.qualified_name(),
                    attribute.value
                )
            }
        }
    }
}

impl Display for NodePtr {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.borrow().fmt_with_indent(f, 0)
    }
}
