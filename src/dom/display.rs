use std::fmt::{self, Display, Formatter};

use super::{AttributeExt, NodeKind, NodePtr};

impl NodePtr {
    fn fmt_with_indent(&self, f: &mut Formatter<'_>, depth: usize) -> fmt::Result {
        let indent = "  ".repeat(depth);
        let data = || self.read_data(str::to_string).unwrap_or_default();
        match self.kind() {
            NodeKind::Document => writeln!(f, "{indent}#document")?,
            NodeKind::Fragment => writeln!(f, "{indent}#document-fragment")?,
            NodeKind::Element => {
                let name = self.name().map(|name| name.local).unwrap_or_default();
                write!(f, "{indent}<{name}")?;
                let attributes = self.read_attributes(<[_]>::to_vec).unwrap_or_default();
                for attribute in attributes {
                    write!(f, " {}=\"{}\"", attribute.qualified_name(), attribute.value)?;
                }
                writeln!(f, ">")?;
            }
            NodeKind::Text => writeln!(f, "{indent}\"{}\"", data())?,
            NodeKind::Comment => writeln!(f, "{indent}<!--{}-->", data())?,
            NodeKind::Doctype => {
                let name = self.doctype().unwrap_or_default().name;
                writeln!(f, "{indent}<!DOCTYPE {name}>")?;
            }
            NodeKind::Attr => {
                if let Some(attribute) = self.attr() {
                    let name = attribute.qualified_name();
                    writeln!(f, "{indent}{name}={:?}", attribute.value)?;
                }
            }
        }
        let mut children = self.children().into_iter();
        children.try_for_each(|child| child.fmt_with_indent(f, depth + 1))
    }
}

impl Display for NodePtr {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.fmt_with_indent(f, 0)
    }
}
