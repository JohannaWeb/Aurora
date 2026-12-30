use super::{Step, TextEdit, Way, byte_offset, utf16_offset};

/// `text` with the caret at `|` and the other end of the selection at `^`.
fn edit(marked: &str) -> TextEdit {
    let caret = marked.find('|').expect("a caret");
    let mut edit = TextEdit::new(marked.replace(['|', '^'], ""));
    let anchor = marked.find('^').unwrap_or(caret);
    let without = |at: usize, other: usize| if other < at { at - 1 } else { at };
    edit.select(without(anchor, caret), without(caret, anchor));
    edit
}

fn marked(edit: &TextEdit) -> String {
    let mut text = edit.text().to_owned();
    let (anchor, focus) = (edit.anchor(), edit.focus());
    text.insert(focus, '|');
    if anchor != focus {
        text.insert(if focus < anchor { anchor + 1 } else { anchor }, '^');
    }
    text
}

#[test]
fn the_caret_steps_through_the_text() {
    use Step::*;
    use Way::*;
    for (before, step, way, extend, after) in [
        ("he|llo", Character, Back, false, "h|ello"),
        ("he|llo", Character, Forward, true, "he^l|lo"),
        ("|hello", Character, Back, false, "|hello"),
        ("h^ell|o", Character, Back, false, "h|ello"),
        ("h|ell^o", Character, Forward, false, "hell|o"),
        ("e\u{301}|x", Character, Back, false, "|e\u{301}x"),
        ("one two|, three", Word, Back, false, "one |two, three"),
        ("one two|, three", Word, Forward, false, "one two, three|"),
        ("one |  two", Word, Back, true, "|one ^  two"),
        ("a\nb|c\nd", Line, Back, false, "a\n|bc\nd"),
        ("a\nb|c\nd", Line, Forward, true, "a\nb^c|\nd"),
        ("a\nb|c\nd", All, Back, false, "|a\nbc\nd"),
        ("a\nb|c\nd", All, Forward, false, "a\nbc\nd|"),
    ] {
        let mut text = edit(before);
        text.step(step, way, extend);
        assert_eq!(marked(&text), after, "{before:?} {step:?} {way:?}");
    }
}

#[test]
fn typing_and_deleting_happen_at_the_caret() {
    use Step::*;
    use Way::*;
    let mut text = edit("he|o");
    text.replace(text.range(), "ll");
    assert_eq!(marked(&text), "hell|o");
    let mut text = edit("a^bcd|e");
    text.replace(text.range(), "ã");
    assert_eq!(marked(&text), "aã|e");
    for (before, step, way, after) in [
        ("he|llo", Character, Back, "h|llo"),
        ("he|llo", Character, Forward, "he|lo"),
        ("h|el^lo", Word, Back, "h|lo"),
        ("one two|", Word, Back, "one |"),
        ("|one two", Word, Forward, "| two"),
        ("|x", Character, Back, "|x"),
        ("x|", Character, Forward, "x|"),
        // The accent goes first, a family or a flag as a whole.
        ("e\u{301}|", Character, Back, "e|"),
        ("a👩\u{200D}👧|", Character, Back, "a|"),
        ("a🇵🇹|", Character, Back, "a|"),
    ] {
        let mut text = edit(before);
        text.replace(text.deletion(step, way), "");
        assert_eq!(marked(&text), after, "{before:?} {step:?} {way:?}");
    }
}

#[test]
fn offsets_translate_between_bytes_and_utf16() {
    let text = "aé😀b";
    for (bytes, units) in [(0, 0), (1, 1), (3, 2), (7, 4), (8, 5)] {
        assert_eq!(utf16_offset(text, bytes), units);
        assert_eq!(byte_offset(text, units), bytes);
    }
    // Into the middle of the emoji, and past the end.
    assert_eq!(byte_offset(text, 3), 3);
    assert_eq!(byte_offset(text, 99), 8);
}
