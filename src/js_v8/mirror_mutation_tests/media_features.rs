use super::super::{blank_dom, test_identity};
use crate::blitz_document::BlitzDocument;
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

/// The media features a desktop browser answers for a standard screen in a
/// browser tab, as Chrome and Ladybird do.
#[test]
fn match_media_answers_desktop_screen_features() {
    let dom = blank_dom();
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));
    let queries = [
        ("(display-mode: browser)", true),
        ("(display-mode: standalone)", false),
        ("(display-mode)", true),
        ("(color-gamut: srgb)", true),
        ("(color-gamut: p3)", false),
        ("(dynamic-range: standard)", true),
        ("(dynamic-range: high)", false),
        ("(video-dynamic-range: standard)", true),
        ("(forced-colors: none)", true),
        ("(forced-colors: active)", false),
        ("(inverted-colors: none)", true),
        ("(scripting: enabled)", true),
        ("(update: fast)", true),
        ("(overflow-block: scroll)", true),
        ("(overflow-inline: scroll)", true),
        ("(min-color: 8)", true),
        ("(color)", true),
        ("(monochrome: 0)", true),
        ("(monochrome)", false),
        ("(color-index: 0)", true),
        ("(grid: 0)", true),
    ];
    for (query, expected) in queries {
        assert_eq!(
            runtime.eval_to_string(&format!("matchMedia('{query}').matches")),
            Ok(expected.to_string()),
            "{query}"
        );
    }
    assert_eq!(
        runtime.eval_to_string("matchMedia('(display-mode: browser)').media"),
        Ok("(display-mode: browser)".to_string())
    );
}
