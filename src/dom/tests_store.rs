//! How long nodes live, and what happens to them when they change pages.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::store::Store;
use super::{Attributes, Node, NodePtr, edit};

fn page() -> NodePtr {
    Node::document(Vec::new())
}

fn store(node: &NodePtr) -> Rc<Store> {
    node.place().expect("not an attribute").store
}

/// How many nodes the page of `node` has after nodes without use are freed.
fn count(node: &NodePtr) -> usize {
    let store = store(node);
    store.sweep();
    store.len()
}

fn element(page: &NodePtr, tag: &str, children: Vec<NodePtr>) -> NodePtr {
    let element = page.new_html_element(tag, Attributes::default());
    edit::replace_children(&element, children).unwrap();
    element
}

#[test]
fn nodes_that_nothing_holds_are_freed() {
    let page = page();
    let empty = count(&page);
    for _ in 0..5_000 {
        element(
            &page,
            "div",
            vec![page.new_text("x"), page.new_comment("y")],
        );
    }
    // That happens now and then without anyone asking for it
    assert!(store(&page).len() < 3_000, "{}", store(&page).len());
    assert_eq!(count(&page), empty);

    let template = element(&page, "template", Vec::new());
    let contents = edit::template_contents(&template).unwrap();
    edit::append_child(&contents, &page.new_text("z")).unwrap();
    edit::attach_shadow(&element(&page, "div", vec![template]), &page.new_fragment());
    page.new_document(super::DocumentMode::Quirks);
    drop(contents);
    assert_eq!(count(&page), empty);
}

#[test]
fn a_tree_stays_while_something_holds_a_node_of_it() {
    let page = page();
    let empty = count(&page);
    let leaf = page.new_text("leaf");
    element(&page, "main", vec![element(&page, "p", vec![leaf.clone()])]);
    assert_eq!(count(&page), empty + 3);
    let main = leaf.parent().unwrap().parent().unwrap();
    assert!(main.is_tag("main"));

    // Also from inside a shadow tree and the contents of a template
    let root = page.new_fragment();
    edit::attach_shadow(&main, &root);
    let template = element(&page, "template", Vec::new());
    let inner = page.new_text("inner");
    edit::append_child(&edit::template_contents(&template).unwrap(), &inner).unwrap();
    edit::append_child(&root, &template).unwrap();
    drop((main, leaf, root, template));
    assert_eq!(count(&page), empty + 7);
    let host = inner
        .parent()
        .and_then(|contents| contents.parent()?.parent()?.shadow_host());
    assert!(host.unwrap().is_tag("main"));

    drop(inner);
    assert_eq!(count(&page), empty);
}

#[test]
fn nodes_in_the_page_need_no_one_to_hold_them() {
    let page = page();
    let empty = count(&page);
    let list = element(
        &page,
        "ul",
        vec![element(&page, "li", vec![page.new_text("1")])],
    );
    edit::append_child(&page, &list).unwrap();
    drop(list);
    assert_eq!(count(&page), empty + 3);
    let item = page.child(0).unwrap().child(0).unwrap();
    assert_eq!(item.child(0).unwrap().text().unwrap(), "1");

    // Only the item is left of it
    let list = page.child(0).unwrap();
    edit::remove_child(&list, &item).unwrap();
    edit::remove_child(&page, &list).unwrap();
    drop(list);
    assert_eq!(count(&page), empty + 2);
    assert!(item.parent().is_none());
    drop(item);
    assert_eq!(count(&page), empty);
}

#[test]
fn a_node_stays_the_same_in_another_page() {
    let (from, to) = (page(), page());
    let (from_empty, to_empty) = (count(&from), count(&to));
    let text = from.new_text("text");
    let host = element(&from, "x-host", vec![text.clone()]);
    edit::set_attribute(&host, "id".into(), "h".into()).unwrap();
    edit::set_custom_element_defined(&host, true);
    let root = from.new_fragment();
    edit::attach_shadow(&host, &root);
    root.set_adopted_sheets(&[7, 8]);
    let template = element(&from, "template", Vec::new());
    let contents = edit::template_contents(&template).unwrap();
    edit::append_child(&root, &template).unwrap();
    edit::append_child(&from, &host).unwrap();
    let wrappers = BTreeMap::from([(host.address(), "host"), (text.address(), "text")]);

    edit::append_child(&to, &host).unwrap();
    assert_eq!(from.child_count(), 0);
    assert_eq!(count(&from), from_empty);
    assert_eq!(count(&to), to_empty + 5);
    for node in [&host, &text, &root, &template, &contents] {
        assert!(Rc::ptr_eq(&store(node), &store(&to)));
    }

    assert!(to.child(0).unwrap() == host);
    assert!(host.parent().unwrap() == to);
    assert!(host.child(0).unwrap() == text);
    assert!(host.shadow_root().unwrap() == root);
    assert!(root.shadow_host().unwrap() == host);
    assert!(root.child(0).unwrap() == template);
    assert!(template.template_contents().unwrap() == contents);
    assert!(contents.parent().unwrap() == template);
    assert_eq!(host.attribute("id").as_deref(), Some("h"));
    assert!(host.is_custom_element_defined());
    assert_eq!(root.adopted_sheets(), [7, 8]);
    assert_eq!(wrappers[&to.child(0).unwrap().address()], "host");
}

#[test]
fn a_page_can_go_before_its_nodes() {
    let page = page();
    let item = element(&page, "li", vec![page.new_text("kept")]);
    let list = element(&page, "ul", vec![item.clone()]);
    edit::append_child(&page, &list).unwrap();
    drop((page, list));
    assert!(item.parent().unwrap().is_tag("ul"));
    assert_eq!(item.child(0).unwrap().text().unwrap(), "kept");
}

#[test]
fn a_deep_tree_is_moved_and_freed() {
    let (from, to) = (page(), page());
    let empty = count(&to);
    let mut tree = from.new_text("bottom");
    for _ in 0..50_000 {
        tree = element(&from, "div", vec![tree]);
    }
    edit::append_child(&to, &tree).unwrap();
    assert_eq!(count(&to), empty + 50_001);
    edit::remove_child(&to, &tree).unwrap();
    drop(tree);
    assert_eq!(count(&to), empty);
}

#[test]
fn children_know_their_place() {
    let page = page();
    let items: Vec<_> = (0..10).map(|_| page.new_text("x")).collect();
    let list = element(&page, "ul", items.clone());
    let places = |items: &[NodePtr]| items.iter().map(NodePtr::index).collect::<Vec<_>>();
    assert_eq!(places(&items), (0..10).map(Some).collect::<Vec<_>>());
    for at in [9, 0, 5, 4, 3, 9] {
        assert_eq!(items[at].index(), Some(at));
    }

    edit::remove_child(&list, &items[3]).unwrap();
    assert_eq!(items[3].index(), None);
    assert_eq!((items[4].index(), items[2].index()), (Some(3), Some(2)));
    edit::insert_before(&list, &items[9], Some(&items[0])).unwrap();
    assert_eq!((items[9].index(), items[8].index()), (Some(0), Some(8)));
    assert!(list.child(9).is_none());

    let root = page.new_fragment();
    edit::attach_shadow(&list, &root);
    assert_eq!(root.index(), None);
}
