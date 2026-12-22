use crate::dom::{Node, NodePtr};
use crate::fetch::{FetchDestination, Initiator};

pub(super) fn collect_styles(
    node_ptr: &NodePtr,
    base_url: Option<&str>,
    identity: &crate::identity::Identity,
    output: &mut String,
) {
    let node = node_ptr.borrow();
    match &*node {
        Node::Document { children, .. } => {
            for child in children {
                collect_styles(child, base_url, identity, output);
            }
        }
        Node::Element(element) => {
            collect_element_styles(element, base_url, identity, output);
            for child in &element.children {
                collect_styles(child, base_url, identity, output);
            }
        }
        Node::Text(_) | Node::Comment(_) | Node::Attr(_) => {}
    }
}

fn collect_element_styles(
    element: &crate::dom::ElementNode,
    base_url: Option<&str>,
    identity: &crate::identity::Identity,
    output: &mut String,
) {
    if element.tag_name == "style" {
        for child in &element.children {
            if let Node::Text(text) = &*child.borrow() {
                output.push_str(&text.content);
                output.push('\n');
            }
        }
    } else if element.tag_name == "link"
        && element.attributes.get("rel").map(String::as_str) == Some("stylesheet")
    {
        collect_link_styles(element, base_url, identity, output);
    }
}

fn collect_link_styles(
    element: &crate::dom::ElementNode,
    base_url: Option<&str>,
    identity: &crate::identity::Identity,
    output: &mut String,
) {
    let (Some(base), Some(href)) = (base_url, element.attributes.get("href")) else {
        return;
    };
    if let Ok(url) = crate::fetch::resolve_relative_url(base, href)
        && let Ok(css) = crate::fetch::fetch_string(
            &url,
            &Initiator::resource(base_url, FetchDestination::Style),
            identity,
        )
    {
        output.push_str(&css);
        output.push('\n');
    }
}
