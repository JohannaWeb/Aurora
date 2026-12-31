//! Transforms given in parts of a box's size, after that size has changed.

use crate::dom::{NodePtr, edit};

use super::BlitzDocument;
use super::tests_layout::laid_out;

fn page(html: &str) -> (NodePtr, BlitzDocument) {
    let document = crate::html::Parser::new(html).parse_document();
    let blitz_doc = laid_out(&document);
    (document, blitz_doc)
}

/// Where along the line `y` the element `id` begins and ends.
fn extent(blitz_doc: &BlitzDocument, id: &str, y: f32) -> Option<(u32, u32)> {
    let is_hit = |x: &u32| {
        blitz_doc
            .hit_test_viewport_point(*x as f32 + 0.5, y)
            .is_some_and(|node| node.attribute("id").as_deref() == Some(id))
    };
    let mut hits = (0..1000).filter(is_hit);
    let first = hits.next()?;
    Some((first, hits.last().unwrap_or(first) + 1))
}

#[test]
fn a_centred_bar_stays_centred_when_the_window_is_resized() {
    let (_, mut blitz_doc) = page(
        "<!doctype html><style>body{margin:0;height:3000px} \
         #bar{position:fixed;left:50%;bottom:0;width:50%;height:50%;transform:translate(-50%,-50%)}\
         </style><div id=bar></div>",
    );
    // At the bottom, then moved up by half of its own height.
    for (width, height) in [(800, 600), (1000, 600), (1000, 400), (600, 800)] {
        blitz_doc.set_viewport(width, height);
        assert!(blitz_doc.perform_layout());
        let (left, right) = (width / 4, width / 4 * 3);
        let (top, bottom) = (height as f32 / 4.0, height as f32 / 4.0 * 3.0);
        let bar = Some((left, right));
        assert_eq!(
            extent(&blitz_doc, "bar", top + 2.0),
            bar,
            "{width}x{height}"
        );
        assert_eq!(extent(&blitz_doc, "bar", bottom - 2.0), bar);
        assert_eq!(extent(&blitz_doc, "bar", top - 2.0), None);
        assert_eq!(extent(&blitz_doc, "bar", bottom + 2.0), None);
    }
}

#[test]
fn a_transform_follows_the_size_its_parent_gives() {
    let (document, mut blitz_doc) = page(
        "<!doctype html><style>body{margin:0} #outer{width:200px} .wide{width:400px!important} \
         #box{height:50px;transform:translateX(50%)}</style>\
         <div id=outer><div><div id=box></div></div></div>",
    );
    assert_eq!(extent(&blitz_doc, "box", 25.0), Some((100, 300)));
    let outer = document
        .subtree()
        .find(|node| node.attribute("id").as_deref() == Some("outer"))
        .unwrap();
    edit::set_attribute(&outer, "class".into(), "wide".into()).unwrap();
    assert!(blitz_doc.sync_set_attribute(&outer, "class", "wide"));
    assert!(blitz_doc.perform_layout());
    assert_eq!(extent(&blitz_doc, "box", 25.0), Some((200, 600)));
}
