use super::*;

#[test]
fn style_text_keeps_braces_in_values_and_drops_important() {
    let style = parse_style_text("content: \"{ ok; }\"; COLOR: red !important; width: 1px");
    let style: Vec<_> = style
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    assert_eq!(
        style,
        [
            ("color", "red"),
            ("content", "\"{ ok; }\""),
            ("width", "1px")
        ]
    );
}
