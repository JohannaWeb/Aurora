use std::borrow::Cow;

use blitz_dom::{BaseDocument, ElementData, NodeData, NodeId};
use markup5ever::ns;

use crate::dom::{AttributeExt, NodePtr, qualified_name};

pub(crate) fn serialize_outer_html(node: &NodePtr) -> String {
    let mut out = String::with_capacity(4096);
    // An attribute is written with its element, never on its own
    if let Some(place) = node.place() {
        serialize_node(&place.store.document.borrow(), place.id, &mut out, false);
    }
    out
}

fn serialize_node(document: &BaseDocument, id: NodeId, out: &mut String, is_rawtext: bool) {
    let Some(node) = document.get_node(id) else {
        return;
    };
    let write_children = |out: &mut String, is_rawtext| {
        for child in &node.children {
            serialize_node(document, *child, out, is_rawtext);
        }
    };
    match &node.data {
        NodeData::Document(_) => {
            let is_doctype = |id: &NodeId| {
                let node = document.get_node(*id);
                node.is_some_and(|node| matches!(node.data, NodeData::Doctype(_)))
            };
            // Documents without one are shown in the same mode
            if !node.children.iter().any(is_doctype) {
                out.push_str("<!DOCTYPE html>\n");
            }
            write_children(out, false);
        }
        NodeData::Fragment | NodeData::ShadowRoot(_) => write_children(out, false),
        NodeData::Element(element) | NodeData::AnonymousBlock(element) => {
            let is_html = element.name.ns == ns!(html);
            let tag = write_start_tag(element, out);

            // <https://html.spec.whatwg.org/multipage/parsing.html#serialising-html-fragments>
            // writes the text in these as it is ("noscript" since scripting is on).
            let is_raw = is_html
                && matches!(
                    &*tag,
                    "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript"
                );

            // The contents of a template are not among its children. Serialize
            // them so Polymer component styles survive the round-trip through
            // Blitz's HTML parser.
            if let Some(contents) = element.template_contents {
                serialize_node(document, contents, out, false);
            }
            write_children(out, is_raw);
            if !(is_html && is_void(&tag)) {
                out.push_str("</");
                out.push_str(&tag);
                out.push('>');
            }
        }
        NodeData::Text(text) if is_rawtext => out.push_str(&text.content),
        NodeData::Text(text) => out.push_str(&html_escape(&text.content)),
        NodeData::Comment { contents } => {
            out.push_str("<!--");
            out.push_str(contents);
            out.push_str("-->");
        }
        NodeData::Doctype(doctype) => {
            out.push_str("<!DOCTYPE ");
            out.push_str(&doctype.name);
            out.push('>');
        }
    }
}

/// Returns the name for the end tag.
fn write_start_tag<'a>(element: &'a ElementData, out: &mut String) -> Cow<'a, str> {
    let tag = match element.name.ns {
        ns!(html) | ns!(svg) | ns!(mathml) => Cow::Borrowed(&*element.name.local),
        _ => qualified_name(&element.name),
    };
    out.push('<');
    out.push_str(&tag);
    for attribute in element.attrs.iter() {
        out.push(' ');
        out.push_str(&attribute.qualified_name());
        out.push_str("=\"");
        out.push_str(&html_escape(&attribute.value).replace('"', "&quot;"));
        out.push('"');
    }
    out.push('>');
    tag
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
    use crate::dom::{Node, edit};
    use std::collections::BTreeMap;

    #[test]
    fn test_serialize_template_contents() {
        let style_text = Node::text("div { color: red; }");
        let style_el = Node::element_with_attributes("style", BTreeMap::new(), vec![style_text]);
        let contents = Node::document_fragment(vec![style_el]);
        let tpl = Node::element("template", vec![]);
        edit::set_template_contents(&tpl, &contents);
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
