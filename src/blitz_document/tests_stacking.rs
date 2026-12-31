//! Boxes whose containing block lies outside the stacking context they belong to.

use vello::Scene;

use crate::dom::{NodePtr, edit};

use super::tests_layout::laid_out;
use super::{BlitzDocument, PaintResult};

const RED: u32 = 0xff00_00ff;
const LIME: u32 = 0xff00_ff00;

/// A page with `css` in which each `[id]` can be found by [`by_id`].
fn page(css: &str, body: &str) -> (NodePtr, BlitzDocument) {
    let html = format!(
        "<!doctype html><style>body{{margin:0;height:3000px}} div{{box-sizing:border-box}} {css}</style>{body}"
    );
    let document = crate::html::Parser::new(&html).parse_document();
    let blitz_doc = laid_out(&document);
    (document, blitz_doc)
}

fn by_id(document: &NodePtr, id: &str) -> NodePtr {
    document
        .subtree()
        .find(|node| node.attribute("id").as_deref() == Some(id))
        .unwrap()
}

/// The id of the element a click at this point of the window goes to.
fn hit(blitz_doc: &BlitzDocument, x: f32, y: f32) -> String {
    blitz_doc
        .hit_test_viewport_point(x, y)
        .and_then(|node| node.attribute("id"))
        .unwrap_or_default()
}

/// The red and lime fills, in painting order.
fn painted(blitz_doc: &mut BlitzDocument) -> Vec<u32> {
    let mut scene = Scene::new();
    assert_eq!(
        blitz_doc.paint_to_scene(&mut scene, 800, 600),
        PaintResult::PaintedCurrentFrame
    );
    let fills = scene.encoding().draw_data.iter().copied();
    fills.filter(|fill| [RED, LIME].contains(fill)).collect()
}

#[test]
fn a_fixed_box_in_a_fixed_box_is_above_it() {
    for z_index in ["auto", "0", "100", "300"] {
        let (_, mut blitz_doc) = page(
            &format!(
                "#layer{{position:fixed;inset:0;z-index:200;background:red}} \
                 #banner{{position:fixed;bottom:0;left:50%;width:400px;height:100px; \
                          transform:translate(-50%,0);z-index:{z_index};background:lime}} \
                 #button{{width:100px;height:100px}}"
            ),
            "<div id=layer><div id=banner><div id=button></div></div></div>",
        );
        for scroll in [0.0, 1000.0] {
            blitz_doc.set_scroll_y(scroll);
            let hits = [
                (250.0, 550.0),
                (590.0, 550.0),
                (100.0, 550.0),
                (250.0, 450.0),
            ]
            .map(|(x, y)| hit(&blitz_doc, x, y));
            assert_eq!(
                hits,
                ["button", "banner", "layer", "layer"],
                "z-index {z_index}, scrolled by {scroll}"
            );
            assert_eq!(painted(&mut blitz_doc), [RED, LIME], "z-index {z_index}");
        }
    }
}

#[test]
fn a_negative_z_index_stays_in_its_stacking_context() {
    let (_, blitz_doc) = page(
        "#layer{position:fixed;inset:0;z-index:2} \
         #under{position:fixed;inset:0;z-index:-1} \
         #page{position:relative;z-index:1;height:3000px}",
        "<div id=page></div><div id=layer><div id=under></div></div>",
    );
    // The layer's own box is above it, the page below both.
    assert_eq!(hit(&blitz_doc, 100.0, 100.0), "under");
}

#[test]
fn a_box_is_placed_by_its_containing_block_wherever_it_is_painted() {
    // `isolation` makes a stacking context, but not a containing block.
    let (_, mut blitz_doc) = page(
        "#outer{position:relative;margin:20px 0 0 30px;width:500px;height:400px} \
         #context{isolation:isolate;margin-left:70px;height:50px} \
         #scroller{position:relative;width:200px;height:200px} \
         #box{position:absolute;left:300px;top:200px;width:50px;height:50px;background:lime} \
         #next{position:relative;z-index:1;width:20px;height:300px;margin-left:310px;background:red}",
        "<div id=outer><div id=context><div id=box style='z-index:9'></div></div>\
         <div id=next></div></div>",
    );
    assert_eq!(hit(&blitz_doc, 332.0, 222.0), "box");
    assert_eq!(hit(&blitz_doc, 378.0, 268.0), "box");
    assert_eq!(hit(&blitz_doc, 382.0, 268.0), "outer");
    // z-index 9 counts within `#context` only, which is below `#next`.
    assert_eq!(hit(&blitz_doc, 350.0, 230.0), "next");
    assert_eq!(painted(&mut blitz_doc), [LIME, RED]);
}

#[test]
fn a_box_is_not_cut_off_by_what_does_not_contain_it() {
    let clipping = [
        "overflow:hidden",
        "overflow:hidden;position:relative;z-index:1",
        "opacity:.5",
        "position:relative;z-index:1;left:-900px",
        "position:relative;z-index:1;top:900px",
    ];
    for style in clipping {
        let (_, mut blitz_doc) = page(
            "#dialog{position:fixed;left:300px;top:200px;width:100px;height:100px;background:lime} \
             #context{position:relative;z-index:3;width:10px;height:10px}",
            &format!(
                "<div id=wrapper style='width:20px;height:20px;{style}'>\
                 <div id=context><div id=dialog></div></div></div>"
            ),
        );
        assert_eq!(hit(&blitz_doc, 350.0, 250.0), "dialog", "in {style}");
        assert_eq!(painted(&mut blitz_doc), [LIME], "in {style}");
    }
}

#[test]
fn what_is_cut_off_is_not_clicked() {
    // Twitch: the player's background is twice as big as the part that shows.
    let row = "#row{display:flex;width:600px;height:200px} #side{width:200px} \
               #main{width:400px;border:10px solid} #big{width:380px;height:180px}";
    for (main, big) in [
        ("overflow:hidden", "transform:scale(2)"),
        ("overflow:hidden", "position:relative;left:-150px"),
        ("overflow:auto", "margin-left:-150px"),
        (
            "overflow:hidden;position:relative",
            "position:absolute;left:-150px",
        ),
        ("overflow-x:clip", "transform:scale(2)"),
        ("contain:paint", "transform:scale(2)"),
    ] {
        let (_, blitz_doc) = page(
            &format!("{row} #main{{{main}}} #big{{{big}}}"),
            "<div id=row><div id=side></div><div id=main><div id=big></div></div></div>",
        );
        let hits =
            [(100.0, 100.0), (205.0, 100.0), (215.0, 100.0)].map(|(x, y)| hit(&blitz_doc, x, y));
        assert_eq!(hits, ["side", "main", "big"], "{main} and {big}");
    }
    // Nothing cuts it off here, or not on this side.
    for main in ["", "overflow-y:clip"] {
        let (_, blitz_doc) = page(
            &format!("{row} #main{{{main}}} #big{{transform:scale(2)}}"),
            "<div id=row><div id=side></div><div id=main><div id=big></div></div></div>",
        );
        assert_eq!(hit(&blitz_doc, 100.0, 100.0), "big", "{main}");
    }
}

#[test]
fn a_box_freed_from_a_clip_is_as_high_as_its_stacking_context() {
    let (_, mut blitz_doc) = page(
        "#app{position:relative;z-index:1;overflow:hidden;height:20px} \
         #dialog{position:fixed;left:0;top:100px;width:200px;height:100px;z-index:999;background:red} \
         #header{position:fixed;left:0;top:100px;width:100px;height:100px;z-index:2;background:lime} \
         #page{position:absolute;inset:0}",
        "<div id=app><div id=dialog></div></div><div id=page></div><div id=header></div>",
    );
    assert_eq!(hit(&blitz_doc, 50.0, 150.0), "header");
    assert_eq!(hit(&blitz_doc, 150.0, 150.0), "dialog");
    assert_eq!(painted(&mut blitz_doc), [RED, LIME]);
}

#[test]
fn a_box_changes_its_painter_when_a_clip_comes_or_goes() {
    let (document, mut blitz_doc) = page(
        "#context{position:relative;z-index:1;width:300px;height:300px;background:red} \
         #dialog{position:fixed;left:50px;top:50px;width:100px;height:100px;z-index:-1;background:lime} \
         .clip{overflow:hidden}",
        "<div id=wrapper><div><div id=context><div id=dialog></div></div></div></div>",
    );
    let wrapper = by_id(&document, "wrapper");
    let lists = |blitz_doc: &mut BlitzDocument| {
        let mut colors = painted(blitz_doc);
        let order = colors.clone();
        colors.sort_unstable();
        colors.dedup();
        assert_eq!(colors.len(), order.len(), "each box is painted once");
        order
    };
    assert_eq!(lists(&mut blitz_doc), [RED, LIME]);
    for class in ["clip", "", "clip"] {
        edit::set_attribute(&wrapper, "class".into(), class.into()).unwrap();
        assert!(blitz_doc.sync_set_attribute(&wrapper, "class", class));
        assert!(blitz_doc.perform_layout());
        lists(&mut blitz_doc);
        assert_eq!(hit(&blitz_doc, 100.0, 100.0), "dialog", "class '{class}'");
    }
}
