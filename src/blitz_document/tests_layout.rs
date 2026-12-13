use markup5ever::{local_name, namespace_prefix, ns};

use crate::dom::{Node, NodePtr, set_parent};

use super::BlitzDocument;
use super::attrs::attr_qual_name_from_str;
#[cfg(debug_assertions)]
use super::attrs::attr_qual_name_to_string;
use super::build::{element_qual_name_from_str, namespace_for_children};
use super::tests_mirror::{attr, test_identity};

pub(super) fn styled_document(css: &str, body_children: Vec<NodePtr>) -> NodePtr {
    let document = Node::document(vec![Node::element(
        "html",
        vec![
            Node::element("head", vec![Node::element("style", vec![Node::text(css)])]),
            Node::element("body", body_children),
        ],
    )]);
    crate::dom::reparent_subtree(&document);
    document
}

pub(super) fn laid_out(document: &NodePtr) -> BlitzDocument {
    let mut blitz_doc = BlitzDocument::try_from_dom(document, None, &test_identity(), 800, 600)
        .expect("Blitz document should build");
    assert!(blitz_doc.perform_layout());
    blitz_doc
}

fn with_shadow_root(host: &NodePtr, shadow_children: Vec<NodePtr>) {
    let shadow_root = Node::document_fragment(shadow_children);
    if let Node::Element(host_el) = &mut *host.borrow_mut() {
        host_el.shadow_root = Some(shadow_root.clone());
    }
    set_parent(&shadow_root, host);
    crate::dom::reparent_subtree(&shadow_root);
}

#[test]
fn html_elements_stay_html_outside_foreign_content() {
    assert_eq!(element_qual_name_from_str("a", &ns!(html)).ns, ns!(html));
    assert_eq!(element_qual_name_from_str("div", &ns!(html)).ns, ns!(html));
}

#[test]
fn svg_and_mathml_roots_enter_foreign_namespaces() {
    assert_eq!(element_qual_name_from_str("svg", &ns!(html)).ns, ns!(svg));
    assert_eq!(element_qual_name_from_str("circle", &ns!(svg)).ns, ns!(svg));
    assert_eq!(
        element_qual_name_from_str("math", &ns!(html)).ns,
        ns!(mathml)
    );
    assert_eq!(
        element_qual_name_from_str("mi", &ns!(mathml)).ns,
        ns!(mathml)
    );
}

#[test]
fn foreign_object_children_return_to_html_namespace() {
    let foreign = element_qual_name_from_str("foreignObject", &ns!(svg));
    let child_ns = namespace_for_children("foreignObject", &foreign.ns);
    assert_eq!(foreign.ns, ns!(svg));
    assert_eq!(element_qual_name_from_str("div", &child_ns).ns, ns!(html));
}

#[test]
fn prefixed_foreign_attrs_get_real_namespaces() {
    let xlink = attr_qual_name_from_str("xlink:href");
    assert_eq!(xlink.prefix, Some(namespace_prefix!("xlink")));
    assert_eq!(xlink.ns, ns!(xlink));
    assert_eq!(xlink.local, local_name!("href"));

    let xmlns = attr_qual_name_from_str("xmlns:xlink");
    assert_eq!(xmlns.prefix, Some(namespace_prefix!("xmlns")));
    assert_eq!(xmlns.ns, ns!(xmlns));
    assert_eq!(xmlns.local, local_name!("xlink"));
}

#[cfg(debug_assertions)]
#[test]
fn debug_attr_names_round_trip_prefixed_names() {
    assert_eq!(
        attr_qual_name_to_string(&attr_qual_name_from_str("xlink:href")),
        "xlink:href"
    );
    assert_eq!(
        attr_qual_name_to_string(&attr_qual_name_from_str("xml:lang")),
        "xml:lang"
    );
    assert_eq!(
        attr_qual_name_to_string(&attr_qual_name_from_str("class")),
        "class"
    );
}

#[test]
fn abspos_root_beside_display_none_siblings_spans_viewport() {
    // Regression (YouTube home): <body> held only display:none <script>s
    // plus an absolutely positioned `ytd-app{left:0;right:0}`. The
    // display:none children left the body classified as an inline root,
    // so the app root was laid out as a shrink-to-fit inline box.
    let app = Node::element(
        "x-app",
        vec![Node::element_with_attributes(
            "div",
            attr("id", "bar"),
            Vec::new(),
        )],
    );
    let document = styled_document(
        "body{margin:0} script{display:none} \
         x-app{display:block;position:absolute;left:0;right:0;top:0} \
         #bar{display:block;height:10px}",
        vec![
            Node::element("script", Vec::new()),
            app.clone(),
            Node::element("script", Vec::new()),
        ],
    );
    let blitz_doc = laid_out(&document);

    let metrics = blitz_doc.dom_node_layout_metrics(&app).unwrap();
    assert_eq!(metrics.width, 800.0);
}

#[test]
fn display_contents_shadow_container_keeps_host_a_block_container() {
    // Regression: a host's only Blitz child is the `display: contents`
    // synthetic shadow container. Its block children must be classified
    // through it, not treated as inline boxes laid out side by side.
    let host = Node::element("x-host", Vec::new());
    let first = Node::element_with_attributes("div", attr("class", "a"), Vec::new());
    let second = Node::element_with_attributes("div", attr("class", "b"), Vec::new());
    with_shadow_root(&host, vec![first.clone(), second.clone()]);
    let document = styled_document(
        "body{margin:0} x-host{display:block} \
         .a{display:block;height:10px} .b{display:block;height:20px}",
        vec![host],
    );
    let blitz_doc = laid_out(&document);

    let a = blitz_doc.dom_node_layout_metrics(&first).unwrap();
    let b = blitz_doc.dom_node_layout_metrics(&second).unwrap();
    assert_eq!((a.x, a.width), (0.0, 800.0));
    assert_eq!((b.x, b.y, b.width), (0.0, a.y + 10.0, 800.0));
}

#[test]
fn child_combinator_matches_through_synthetic_shadow_container() {
    // ShadyDOM-scoped CSS (`ytd-page-manager > .ytd-page-manager`)
    // expects shadow content to be the host's direct children.
    let host = Node::element("x-host", Vec::new());
    let item = Node::element_with_attributes("div", attr("class", "item"), Vec::new());
    with_shadow_root(&host, vec![item.clone()]);
    let document = styled_document(
        "body{margin:0} x-host{display:block} \
         x-host > .item{display:block;width:123px;height:5px}",
        vec![host],
    );
    let blitz_doc = laid_out(&document);

    assert_eq!(
        blitz_doc.dom_node_layout_metrics(&item).unwrap().width,
        123.0
    );
}

#[test]
fn fixed_box_is_anchored_to_viewport_not_parent() {
    // Taffy positions `position: fixed` like `absolute` against the layout
    // parent; a parent pushed down by a (collapsed) margin must not drag
    // a `top: 0` fixed header down with it.
    let bar = Node::element_with_attributes("div", attr("id", "bar"), Vec::new());
    let wrap = Node::element_with_attributes(
        "div",
        attr("id", "wrap"),
        vec![
            bar.clone(),
            Node::element_with_attributes("div", attr("id", "inner"), Vec::new()),
        ],
    );
    let document = styled_document(
        "body{margin:0} #wrap{display:block;margin-top:56px;margin-left:30px} \
         #inner{display:block;height:10px} \
         #bar{display:block;position:fixed;top:0;right:0;width:100px;height:20px}",
        vec![wrap.clone()],
    );
    let blitz_doc = laid_out(&document);

    let wrap_metrics = blitz_doc.dom_node_layout_metrics(&wrap).unwrap();
    assert_eq!((wrap_metrics.x, wrap_metrics.y), (30.0, 56.0));
    let bar_metrics = blitz_doc.dom_node_layout_metrics(&bar).unwrap();
    assert_eq!((bar_metrics.x, bar_metrics.y), (700.0, 0.0));
}

#[test]
fn layout_queries_on_text_and_comment_nodes_do_not_panic() {
    // Scrolling measures `document_height`, which walks every child,
    // text and comment nodes included. Those have no layout box; reading
    // one used to panic in blitz-dom's `Node::layout_data`.
    let text = Node::text("tall text".to_string());
    let block = Node::element_with_attributes("div", attr("id", "block"), vec![text.clone()]);
    let comment = Node::comment("note".to_string());
    let document = styled_document("body{margin:0} #block{height:300px}", vec![block, comment]);
    let blitz_doc = laid_out(&document);

    assert_eq!(blitz_doc.document_height(), 300.0);
    assert_eq!(
        blitz_doc.dom_node_layout_metrics(&text).map(|m| m.width),
        Some(0.0)
    );
}

#[test]
fn stylesheet_load_for_removed_node_is_ignored() {
    // Scripts can remove a <link> before its stylesheet finishes loading;
    // the late response must not panic and poison later frames.
    let mut blitz_doc = laid_out(&styled_document("body{margin:0}", Vec::new()));
    let doc = &mut blitz_doc.inner;
    let root_id = doc.root_node().id;
    let link_id = {
        let mut mutator = doc.mutate();
        let id = mutator.create_element(element_qual_name_from_str("link", &ns!(html)), Vec::new());
        mutator.append_children(root_id, &[id]);
        mutator.remove_and_drop_node(id);
        id
    };
    let sheet = doc.make_stylesheet("div{color:red}", style::stylesheets::Origin::Author);
    doc.load_resource(blitz_dom::net::ResourceLoadResponse {
        request_id: 0,
        node_id: Some(link_id),
        resolved_url: None,
        result: Ok(blitz_dom::net::Resource::Css(sheet)),
    });

    assert!(blitz_doc.perform_layout());
}
