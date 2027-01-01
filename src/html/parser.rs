use std::io::Cursor;

use html5ever::driver::parse_fragment_for_element;
use html5ever::interface::QualName;
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::{Attribute, ParseOpts, parse_document};
use markup5ever::ExpandedName;

use crate::dom::{Attributes, DoctypeData, DocumentMode, Node, NodeKind, NodePtr, edit};

pub struct Parser<'a> {
    source: &'a str,
}

impl<'a> Parser<'a> {
    pub fn new(source: &'a str) -> Self {
        Self { source }
    }

    pub fn parse_document(&mut self) -> NodePtr {
        let page = Node::document_with_mode(Vec::new(), DocumentMode::NoQuirks);
        let sink = AuroraTreeSink::new(page);
        let mut bytes = Cursor::new(self.source.as_bytes());
        parse_document(sink, ParseOpts::default())
            .from_utf8()
            .read_from(&mut bytes)
            .expect("html5ever should parse from an in-memory buffer")
    }

    /// Parses the source as the contents of an element named `context`, which
    /// may have a `<form>` around it. The result is for the page of `node`.
    /// <https://html.spec.whatwg.org/multipage/parsing.html#parsing-html-fragments>
    pub fn parse_fragment(
        &mut self,
        node: &NodePtr,
        context: QualName,
        in_form: bool,
    ) -> Vec<NodePtr> {
        let sink = AuroraTreeSink::new(node.new_document(DocumentMode::NoQuirks));
        let element = |name| sink.create_element(name, Vec::new(), ElementFlags::default());
        let form = in_form.then(|| {
            element(QualName::new(
                None,
                html5ever::ns!(html),
                html5ever::local_name!("form"),
            ))
        });
        let context = element(context);
        let scripting = true;
        let doc = parse_fragment_for_element(sink, ParseOpts::default(), context, scripting, form)
            .one(self.source);
        // The nodes are in an <html> element that is not part of the result
        let Some(root) = doc.children().into_iter().find(NodePtr::is_element) else {
            return Vec::new();
        };
        take_children(&root)
    }
}

/// `node`'s children, out of their tree.
fn take_children(node: &NodePtr) -> Vec<NodePtr> {
    let children = node.children();
    let _ = edit::replace_children(node, Vec::new());
    children
}

struct AuroraTreeSink {
    document: HtmlHandle,
}

#[derive(Clone)]
struct HtmlHandle {
    node: NodePtr,
    name: Option<QualName>,
}

impl AuroraTreeSink {
    fn new(document: NodePtr) -> Self {
        Self {
            document: HtmlHandle {
                node: document,
                name: Some(QualName::new(
                    None,
                    html5ever::namespace_url!(""),
                    html5ever::local_name!(""),
                )),
            },
        }
    }

    /// Inserts before `reference`, or at the end without one. Text joins the
    /// text that is there already:
    /// <https://html.spec.whatwg.org/multipage/parsing.html#insert-a-character>.
    fn insert(&self, parent: &NodePtr, child: NodeOrText<HtmlHandle>, reference: Option<&NodePtr>) {
        let node = match child {
            NodeOrText::AppendNode(handle) => handle.node,
            NodeOrText::AppendText(text) => {
                let end = match reference {
                    Some(reference) => reference.index(),
                    None => Some(parent.child_count()),
                };
                let previous = end.and_then(|end| parent.child(end.checked_sub(1)?));
                if previous.is_some_and(|previous| edit::append_text(&previous, &text)) {
                    return;
                }
                parent.new_text(text)
            }
        };
        let _ = edit::insert_before(parent, &node, reference);
    }
}

/// The parser gives `xlink:href` and the like on foreign elements a namespace.
fn dom_attribute(attribute: Attribute) -> crate::dom::Attribute {
    crate::dom::Attribute {
        name: attribute.name,
        value: attribute.value.to_string(),
    }
}

impl TreeSink for AuroraTreeSink {
    type Handle = HtmlHandle;
    type Output = NodePtr;
    type ElemName<'a> = ExpandedName<'a>;

    fn finish(self) -> Self::Output {
        prune_whitespace_text(&self.document.node);
        self.document.node
    }

    fn parse_error(&self, _msg: std::borrow::Cow<'static, str>) {}

    fn get_document(&self) -> Self::Handle {
        self.document.clone()
    }

    fn elem_name<'b>(&'b self, target: &'b Self::Handle) -> ExpandedName<'b> {
        target
            .name
            .as_ref()
            .expect("html5ever handle must carry an expanded name")
            .expanded()
    }

    fn create_element(
        &self,
        name: QualName,
        attrs: Vec<Attribute>,
        _flags: ElementFlags,
    ) -> Self::Handle {
        let mut attributes = Attributes::default();
        for attribute in attrs {
            attributes.set(dom_attribute(attribute));
        }
        let node = self.document.node.new_element(name.clone(), attributes);

        HtmlHandle {
            node,
            name: Some(name),
        }
    }

    fn create_comment(&self, text: StrTendril) -> Self::Handle {
        HtmlHandle {
            node: self.document.node.new_comment(text),
            name: None,
        }
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> Self::Handle {
        HtmlHandle {
            node: self.document.node.new_text(""),
            name: None,
        }
    }

    fn append(&self, parent: &Self::Handle, child: NodeOrText<Self::Handle>) {
        self.insert(&parent.node, child, None);
    }

    fn append_before_sibling(&self, sibling: &Self::Handle, child: NodeOrText<Self::Handle>) {
        if let Some(parent) = sibling.node.parent() {
            self.insert(&parent, child, Some(&sibling.node));
        }
    }

    fn append_based_on_parent_node(
        &self,
        element: &Self::Handle,
        prev_element: &Self::Handle,
        child: NodeOrText<Self::Handle>,
    ) {
        match element.node.parent() {
            Some(parent) => self.insert(&parent, child, Some(&element.node)),
            None => self.insert(&prev_element.node, child, None),
        }
    }

    fn append_doctype_to_document(
        &self,
        name: StrTendril,
        public_id: StrTendril,
        system_id: StrTendril,
    ) {
        let document = &self.document.node;
        let doctype = document.new_doctype(DoctypeData {
            name: name.to_string(),
            public_id: public_id.to_string(),
            system_id: system_id.to_string(),
        });
        let _ = edit::insert_before(document, &doctype, None);
    }

    fn get_template_contents(&self, target: &Self::Handle) -> Self::Handle {
        let contents = edit::template_contents(&target.node);
        HtmlHandle {
            node: contents.unwrap_or_else(|| target.node.clone()),
            name: None,
        }
    }

    fn same_node(&self, x: &Self::Handle, y: &Self::Handle) -> bool {
        x.node == y.node
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        let mode = match mode {
            QuirksMode::NoQuirks => DocumentMode::NoQuirks,
            QuirksMode::Quirks => DocumentMode::Quirks,
            QuirksMode::LimitedQuirks => DocumentMode::LimitedQuirks,
        };
        edit::set_document_mode(&self.document.node, mode);
    }

    fn add_attrs_if_missing(&self, target: &Self::Handle, attrs: Vec<Attribute>) {
        for attribute in attrs {
            let is_known =
                |known: &[crate::dom::Attribute]| known.iter().any(|it| it.name == attribute.name);
            if target.node.read_attributes(is_known) == Some(false) {
                edit::set_attribute_ns(&target.node, dom_attribute(attribute));
            }
        }
    }

    fn remove_from_parent(&self, target: &Self::Handle) {
        if let Some(parent) = target.node.parent() {
            let _ = edit::remove_child(&parent, &target.node);
        }
    }

    fn reparent_children(&self, node: &Self::Handle, new_parent: &Self::Handle) {
        for child in take_children(&node.node) {
            let _ = edit::insert_before(&new_parent.node, &child, None);
        }
    }

    fn mark_script_already_started(&self, _node: &Self::Handle) {}
}

/// Drops text that is only white space, except where it shows or is code.
fn prune_whitespace_text(root: &NodePtr) {
    let mut pending = vec![(root.clone(), false)];
    while let Some((node, in_kept)) = pending.pop() {
        let mut kinds = ["script", "style", "textarea", "title"].iter();
        let keeps_all = match node.kind() {
            NodeKind::Element => kinds.any(|kind| node.is_tag(kind)),
            _ => in_kept,
        };
        let is_blank = |data: &str| data.trim().is_empty();
        let children = node.children();
        let is_kept = |child: &NodePtr| {
            keeps_all || child.kind() != NodeKind::Text || child.read_data(is_blank) == Some(false)
        };
        let kept: Vec<_> = children.iter().filter(|it| is_kept(it)).cloned().collect();
        if kept.len() < children.len() {
            let _ = edit::replace_children(&node, kept.clone());
        }
        pending.extend(kept.into_iter().map(|child| (child, keeps_all)));
    }
}
