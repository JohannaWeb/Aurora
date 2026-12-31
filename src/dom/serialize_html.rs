use std::borrow::Cow;

use markup5ever::ns;

use crate::dom::{AttributeExt, Node, NodePtr, qualified_name};

pub(crate) fn serialize_outer_html(node: &NodePtr) -> String {
    let mut buf = String::with_capacity(4096);
    serialize_node(node, &mut buf, false);
    buf
}

fn serialize_node(node: &NodePtr, out: &mut String, is_rawtext: bool) {
    match &*node.borrow() {
        Node::Document { children, .. } => {
            // Documents without one are shown in the same mode
            if !children.iter().any(|child| child.doctype().is_some()) {
                out.push_str("<!DOCTYPE html>\n");
            }
            for child in children {
                serialize_node(child, out, false);
            }
        }
        // A template's contents, or a shadow root
        Node::Fragment(fragment) => {
            for child in &fragment.children {
                serialize_node(child, out, false);
            }
        }
        Node::Element(el) => {
            let is_html = el.name.ns == ns!(html);
            let tag = match el.name.ns {
                ns!(html) | ns!(svg) | ns!(mathml) => Cow::Borrowed(&*el.name.local),
                _ => qualified_name(&el.name),
            };
            let tag = &*tag;
            out.push('<');
            out.push_str(tag);
            for attribute in el.attributes.iter() {
                out.push(' ');
                out.push_str(&attribute.qualified_name());
                out.push_str("=\"");
                out.push_str(&html_escape(&attribute.value).replace('"', "&quot;"));
                out.push('"');
            }
            out.push('>');

            // <https://html.spec.whatwg.org/multipage/parsing.html#serialising-html-fragments>
            // writes the text in these as it is ("noscript" since scripting is on).
            let el_is_raw = is_html
                && matches!(
                    tag,
                    "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript"
                );

            // <template> elements store their inert content in template_contents,
            // not children. Serialize it so Polymer component styles survive the
            // round-trip through Blitz's HTML parser.
            if let Some(ref content) = el.template_contents {
                serialize_node(content, out, false);
            }

            for child in &el.children {
                serialize_node(child, out, el_is_raw);
            }
            if !(is_html && is_void(tag)) {
                out.push_str("</");
                out.push_str(tag);
                out.push('>');
            }
        }
        Node::Text(t) => {
            if is_rawtext {
                out.push_str(&t.content);
            } else {
                out.push_str(&html_escape(&t.content));
            }
        }
        Node::Comment(t) => {
            out.push_str("<!--");
            out.push_str(&t.content);
            out.push_str("-->");
        }
        Node::Doctype(doctype) => {
            out.push_str("<!DOCTYPE ");
            out.push_str(&doctype.data.name);
            out.push('>');
        }
        // Written with its element, never on its own.
        Node::Attr(_) => {}
    }
}

fn is_void(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\u{a0}', "&nbsp;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::Node;
    use markup5ever::QualName;
    use std::collections::BTreeMap;

    #[test]
    fn test_serialize_template_contents() {
        let style_text = Node::text("div { color: red; }");
        let style_el = Node::element_with_attributes("style", BTreeMap::new(), vec![style_text]);
        let content_fragment = Node::document(vec![style_el]);
        let tpl = NodePtr::new(Node::Element(crate::dom::node::ElementNode {
            name: QualName::new(None, ns!(html), "template".into()),
            attributes: Default::default(),
            children: vec![],
            template_contents: Some(content_fragment),
            shadow_root: None,
            custom_element_defined: false,
            parent: Default::default(),
        }));
        let doc = Node::document(vec![tpl]);
        let serialized = serialize_outer_html(&doc);
        assert!(
            serialized.contains("<style>div { color: red; }</style>"),
            "{serialized}"
        );
        assert!(serialized.contains("<template>"), "{serialized}");
        assert!(serialized.contains("</template>"), "{serialized}");
    }

    #[test]
    fn test_serialize_doctype_and_rawtext() {
        let text_in_style = Node::text("body > div { color: red; & }");
        let style_el = Node::element_with_attributes("style", BTreeMap::new(), vec![text_in_style]);
        let normal_text = Node::text("Hello <world> &");
        let div_el = Node::element_with_attributes("div", BTreeMap::new(), vec![normal_text]);
        let doc = Node::document(vec![style_el, div_el]);

        let serialized = serialize_outer_html(&doc);
        assert_eq!(
            serialized,
            "<!DOCTYPE html>\n<style>body > div { color: red; & }</style><div>Hello &lt;world&gt; &amp;</div>"
        );
    }
}
