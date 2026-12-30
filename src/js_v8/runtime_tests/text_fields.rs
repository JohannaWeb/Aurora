//! Typing, selecting and clicking in text fields.

use super::{V8Runtime, runtime_with_render_doc};
use crate::dom::NodePtr;
use crate::html::Parser;
use crate::js_engine::{InputDispatcher, KeyInput, NavigationHost};

/// A page whose fields log the events they get into `seen`.
struct Page {
    dom: NodePtr,
    runtime: V8Runtime,
}

impl Page {
    fn new(body: &str) -> Self {
        let style = "body{margin:0;font:16px monospace}\
                     input,textarea{display:block;margin:0;border:0;padding:0;font:16px monospace;\
                     width:300px;height:20px}textarea{height:100px}";
        let dom = Parser::new(&format!(
            "<!doctype html><html><head><style>{style}</style></head><body>{body}</body></html>"
        ))
        .parse_document();
        let mut runtime = runtime_with_render_doc(dom.clone());
        let log = "globalThis.seen = [];
            globalThis.$ = (id) => document.getElementById(id);
            for (const type of ['beforeinput', 'input', 'change', 'select', 'submit'])
                document.addEventListener(type, (e) => seen.push(
                    [type, e.inputType, e.data].filter((x) => x != null).join(':')));
            globalThis.sel = (id) => { const f = $(id), v = f.value;
                return v.slice(0, f.selectionStart) + '[' + v.slice(f.selectionStart, f.selectionEnd)
                    + ']' + v.slice(f.selectionEnd); }; ''";
        runtime.eval_to_string(log).unwrap();
        Self { dom, runtime }
    }

    fn eval(&mut self, script: &str) -> String {
        self.runtime.eval_to_string(script).unwrap()
    }

    /// The field's value with brackets around the selection.
    fn field(&mut self, id: &str) -> String {
        self.eval(&format!("sel('{id}')"))
    }

    /// Presses keys such as `a`, `Backspace`, `ctrl+ArrowLeft`.
    fn press(&mut self, keys: &[&str]) {
        for key in keys {
            let mut parts: Vec<&str> = key.split('+').collect();
            let name = parts.pop().unwrap();
            let has = |modifier| parts.contains(&modifier);
            // What the window system calls the text of these keys.
            let text = match name {
                "Enter" => Some("\r"),
                "Backspace" => Some("\u{8}"),
                "Delete" => Some("\u{7f}"),
                name if name.chars().count() == 1 => Some(name),
                _ => None,
            };
            self.runtime.dispatch_key(&KeyInput {
                key: name.into(),
                text: text.map(Into::into),
                shift: has("shift"),
                ctrl: has("ctrl"),
                ..KeyInput::default()
            });
        }
    }

    fn node(&self, id: &str) -> NodePtr {
        super::super::selectors::query::find_by_id(&self.dom, id).unwrap()
    }

    fn mouse_down(&mut self, id: &str, (x, y): (f32, f32), shift: bool, clicks: u32) {
        let node = self.node(id);
        self.runtime
            .dispatch_mouse_down(&node, x, y, u32::from(shift), clicks);
    }

    /// Where the character number `index` starts in a one-line field.
    fn x_of(&mut self, index: usize) -> f32 {
        let probe =
            "(() => { const s = document.createElement('span'); s.textContent = 'x'.repeat(100);
            s.style.display = 'inline-block';
            document.body.append(s); const w = s.getBoundingClientRect().width / 100;
            s.remove(); return String(w); })()";
        self.eval(probe).parse::<f32>().unwrap() * index as f32
    }
}

#[test]
fn keys_edit_the_text_at_the_caret() {
    let mut page = Page::new("<input id=a value='Hello world'><textarea id=t>one\ntwo</textarea>");
    page.eval("$('a').focus(); $('a').setSelectionRange(5, 5); ''");
    page.press(&["!", "Backspace", "Backspace", "Delete", "X"]);
    assert_eq!(page.field("a"), "HellX[]world");
    page.press(&["Home", "ArrowRight", "shift+ArrowRight", "shift+End"]);
    assert_eq!(page.field("a"), "H[ellXworld]");
    page.press(&["i", " ", "y", "o", "u", "ctrl+ArrowLeft", "shift+Home"]);
    assert_eq!(page.field("a"), "[Hi ]you");
    page.press(&["ArrowRight", "ctrl+Delete", "ctrl+Backspace"]);
    assert_eq!(page.field("a"), "[]");
    page.press(&["ctrl+z", "ctrl+z", "ctrl+z"]);
    assert_eq!(page.field("a"), "H[ellXworld]");
    page.press(&["ctrl+shift+Z"]);
    assert_eq!(page.field("a"), "Hi []you");
    page.press(&["ctrl+a"]);
    assert_eq!(page.field("a"), "[Hi you]");

    page.eval("$('t').focus(); $('t').setSelectionRange(3, 3); ''");
    page.press(&["Enter", "ã"]);
    assert_eq!(page.field("t"), "one\nã[]\ntwo");
    page.press(&["ArrowDown", "ArrowDown", "End", "ArrowUp"]);
    assert_eq!(page.field("t"), "one\nã[]\ntwo");
    // The column is that of the End in the last line.
    page.press(&["ArrowUp"]);
    assert_eq!(page.field("t"), "one[]\nã\ntwo");
    page.press(&["shift+ArrowUp"]);
    assert_eq!(page.field("t"), "[one]\nã\ntwo");
}

#[test]
fn the_page_hears_about_edits_and_can_stop_them() {
    let mut page = Page::new(
        "<form><input id=a value=ab><input id=ro readonly value=ro><input id=max maxlength=3></form>",
    );
    page.eval("$('a').focus(); $('a').select(); ''");
    page.press(&["x", "Backspace", "Backspace", "y"]);
    page.eval(
        "document.addEventListener('beforeinput', (e) => { if (e.data === 'q') e.preventDefault(); }); ''",
    );
    page.press(&["q", "Enter"]);
    assert_eq!(
        page.eval("seen.splice(0).join(' ')"),
        "beforeinput:insertText:x input:insertText:x \
         beforeinput:deleteContentBackward input:deleteContentBackward \
         beforeinput:insertText:y input:insertText:y beforeinput:insertText:q change submit"
    );
    page.press(&["z"]);
    page.eval("seen.length = 0; $('ro').focus(); ''");
    assert_eq!(page.eval("seen.splice(0).join(' ')"), "change");
    page.press(&["End", "x", "Backspace", "shift+Home"]);
    assert_eq!(page.field("ro"), "[ro]");
    page.eval("$('max').focus(); ''");
    page.press(&["1", "2", "3", "4"]);
    assert_eq!(page.field("max"), "123[]");
    page.press(&["shift+ArrowLeft", "4"]);
    assert_eq!(page.field("max"), "124[]");
}

#[test]
fn clicks_and_drags_select() {
    let mut page = Page::new(
        "<input id=a value='Hello big world'><input id=p type=password value='two words'>\
         <textarea id=t>one\ntwo\nthree</textarea>",
    );
    let x = page.x_of(3) + 1.0;
    page.mouse_down("a", (x, 10.0), false, 1);
    assert_eq!(page.field("a"), "Hel[]lo big world");
    page.press(&["-"]);
    assert_eq!(page.field("a"), "Hel-[]lo big world");
    let x = page.x_of(8) + 1.0;
    page.mouse_down("a", (x, 10.0), true, 1);
    assert_eq!(page.field("a"), "Hel-[lo b]ig world");
    page.mouse_down("a", (x, 10.0), false, 2);
    assert_eq!(page.field("a"), "Hel-lo [big] world");
    page.mouse_down("a", (x, 10.0), false, 3);
    assert_eq!(page.field("a"), "[Hel-lo big world]");

    page.mouse_down("a", (x, 10.0), false, 1);
    let to = page.x_of(4) + 1.0;
    assert!(page.runtime.drag_selection(to, 10.0));
    assert_eq!(page.field("a"), "Hel-[lo b]ig world");
    // Also from outside the field.
    assert!(page.runtime.drag_selection(290.0, 90.0));
    assert_eq!(page.field("a"), "Hel-lo b[ig world]");
    page.press(&["!"]);
    assert_eq!(page.field("a"), "Hel-lo b![]");

    // The words of a password stay a secret.
    page.mouse_down("p", (x, 30.0), false, 2);
    assert_eq!(page.field("p"), "[two words]");

    // In the second line of the textarea.
    let x = page.x_of(2) + 1.0;
    let line = page.eval("String($('t').getBoundingClientRect().top)");
    let y = line.parse::<f32>().unwrap() + 27.0;
    page.mouse_down("t", (x, y), false, 1);
    assert_eq!(page.field("t"), "one\ntw[]o\nthree");
    page.mouse_down("p", (x, y), false, 1);
    assert!(!page.runtime.drag_selection(0.0, 0.0));
}

#[test]
fn script_reads_and_changes_the_selection() {
    let mut page =
        Page::new("<input id=a><input id=n type=number value=12><textarea id=t></textarea>");
    let result = page.eval(
        r#"(() => {
            const out = [], a = $('a'), t = $('t'), n = $('n');
            const thrown = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } };
            a.value = 'a😀bc'; out.push(sel('a'), a.selectionDirection);
            a.setSelectionRange(1, 3, 'backward');
            out.push(sel('a'), a.selectionDirection, a.selectionStart, a.selectionEnd);
            a.value = 'a😀bc'; out.push(sel('a'));
            a.setRangeText('XYZ'); out.push(sel('a'));
            a.setRangeText('-', 0, 1, 'end'); out.push(sel('a'));
            a.selectionStart = 99; out.push(sel('a'));
            a.selectionEnd = 2; out.push(sel('a'));
            out.push(thrown(() => a.setRangeText('', 3, 2)), thrown(() => a.setRangeText('', 3)),
                thrown(() => a.setRangeText('', 1, 2, 'middle')));
            out.push(n.selectionStart, thrown(() => n.setSelectionRange(0, 1)), thrown(() => n.select()));
            t.value = 'x\r\ny'; t.select();
            out.push(JSON.stringify(sel('t')), t.textLength, t.selectionDirection);
            a.value = 'one\ntwo'; out.push(a.value);
            return out.join('|');
        })()"#,
    );
    assert_eq!(
        result,
        "a😀bc[]|none|a[😀]bc|backward|1|3|a[😀]bc|a[XYZ]bc|-[]XYZbc|-XYZbc[]|-X[]YZbc|IndexSizeError|TypeError\
         |TypeError||InvalidStateError|none|\"[x\\ny]\"|3|none|onetwo"
    );
}

#[test]
fn text_is_copied_cut_and_pasted() {
    let mut page = Page::new(
        "<input id=a value='Hello world'><input id=p type=password value=secret><textarea id=t></textarea>",
    );
    page.eval("$('a').focus(); $('a').setSelectionRange(0, 5); ''");
    page.press(&["ctrl+c", "End", "ctrl+v"]);
    assert_eq!(page.field("a"), "Hello worldHello[]");
    page.press(&["ctrl+shift+ArrowLeft", "ctrl+x"]);
    assert_eq!(page.field("a"), "Hello []");
    assert_eq!(crate::clipboard::read_text().as_deref(), Some("worldHello"));
    assert_eq!(
        page.eval("seen.splice(0).filter((x) => x.startsWith('input')).join(' ')"),
        "input:insertFromPaste:Hello input:deleteByCut"
    );
    page.press(&["ctrl+z"]);
    assert_eq!(page.field("a"), "Hello [worldHello]");

    page.eval("$('p').select(); ''");
    page.press(&["ctrl+c", "ctrl+x"]);
    assert_eq!(page.field("p"), "[secret]");
    assert_eq!(crate::clipboard::read_text().as_deref(), Some("worldHello"));

    // Lines stay lines only where there is room for them.
    crate::clipboard::write_text("one\r\ntwo\n".into());
    page.eval("$('t').focus(); ''");
    page.press(&["shift+Insert"]);
    assert_eq!(
        page.eval("JSON.stringify($('t').value)"),
        "\"one\\ntwo\\n\""
    );
    page.eval("$('a').select(); ''");
    page.press(&["ctrl+v"]);
    assert_eq!(page.field("a"), "one two[]");
}

#[test]
fn the_page_can_take_part_in_copying_and_pasting() {
    let mut page = Page::new("<p>text</p><input id=a value=abc>");
    page.eval(
        "document.addEventListener('copy', (e) => {
            seen.push([e.target.localName, e.clipboardData.types.length, e.isTrusted].join());
            if (e.target.localName !== 'body') return;
            e.clipboardData.setData('text/plain', 'from the page');
            e.preventDefault();
         });
         document.addEventListener('paste', (e) => {
            const data = e.clipboardData;
            data.setData('text', 'changed');
            seen.push([data.types.join('+'), data.getData('Text'), data.items[0].kind, data.files.length].join());
            data.items[0].getAsString((text) => seen.push('item ' + text));
            if ($('a').value === 'abc') e.preventDefault();
         }); ''",
    );
    page.press(&["ctrl+c"]);
    assert_eq!(
        crate::clipboard::read_text().as_deref(),
        Some("from the page")
    );
    page.eval("$('a').focus(); ''");
    page.press(&["ctrl+c", "ctrl+v"]);
    assert_eq!(page.field("a"), "[]abc");
    assert_eq!(
        page.eval("seen.join(' ')"),
        "body,0,true input,0,true text/plain,from the page,string,0 item from the page"
    );
    let made = "(() => { const d = new DataTransfer(); d.setData('text', 1); d.setData('URL', 'u');
        const all = [...d.types].join(); d.clearData('text'); let error = '';
        try { Object.getOwnPropertyDescriptor(DataTransfer.prototype, 'types').get.call({}); }
        catch (e) { error = e.name; }
        return [all, d.types.length, d.getData('text'), String(d), error].join('|'); })()";
    assert_eq!(
        page.eval(made),
        "text/plain,text/uri-list|1||[object DataTransfer]|TypeError"
    );
}

#[test]
fn pages_copy_only_after_the_user_pressed_something() {
    let mut page = Page::new("<button id=b>Copy</button><textarea id=t>all of it</textarea>");
    page.runtime.set_document_url("https://example.com/");
    crate::clipboard::write_text("before".into());
    page.eval(
        "globalThis.copy = () => { $('t').select(); return document.execCommand('copy'); };
         globalThis.write = () => navigator.clipboard.writeText('by script')
            .then(() => seen.push('written'), (e) => seen.push(e.name));
         seen.push(copy(), document.queryCommandSupported('copy'), document.queryCommandSupported('paste'));
         write(); ''",
    );
    assert_eq!(
        page.eval("seen.splice(0).join(' ')"),
        "false true false NotAllowedError"
    );
    assert_eq!(crate::clipboard::read_text().as_deref(), Some("before"));

    page.mouse_down("b", (1.0, 1.0), false, 1);
    assert_eq!(page.eval("String(copy())"), "true");
    assert_eq!(crate::clipboard::read_text().as_deref(), Some("all of it"));
    page.eval("write(); navigator.clipboard.readText().catch((e) => seen.push(e.name)); ''");
    assert_eq!(crate::clipboard::read_text().as_deref(), Some("by script"));
    assert_eq!(
        page.eval("[seen.join(' '), document.execCommand('insertText', false, 'new'), $('t').value].join('|')"),
        "written NotAllowedError|true|new"
    );
}

#[test]
fn text_of_the_page_is_selected_and_copied() {
    let mut page = Page::new(
        "<p id=p style='margin:0;height:20px'>Hello <b>bold</b> world</p>\
         <p id=q style='margin:0;height:20px'>second line</p>\
         <a id=l href=/x style='display:block;height:20px'>a link</a>\
         <p id=n style='margin:0;height:20px;user-select:none'><span>nothing</span></p>\
         <input id=a value=field>",
    );
    let copied = |page: &mut Page| {
        crate::clipboard::write_text(String::new());
        page.press(&["ctrl+c"]);
        crate::clipboard::read_text().unwrap_or_default()
    };
    let y = 8.0;
    page.mouse_down("p", (2.0, y), false, 1);
    assert_eq!(copied(&mut page), "");
    assert!(page.runtime.drag_selection(290.0, y));
    assert_eq!(copied(&mut page), "Hello bold world");
    assert!(page.runtime.drag_selection(290.0, y + 20.0));
    assert_eq!(copied(&mut page), "Hello bold world\nsecond line");

    page.mouse_down("q", (4.0, y + 20.0), false, 2);
    assert_eq!(copied(&mut page), "second");
    page.mouse_down("q", (4.0, y + 20.0), false, 3);
    assert_eq!(copied(&mut page), "second line");

    for (id, line) in [("l", 2.0), ("n", 3.0)] {
        page.mouse_down(id, (4.0, y + 20.0 * line), false, 2);
        assert!(!page.runtime.drag_selection(290.0, y + 20.0 * line));
        assert_eq!(copied(&mut page), "", "{id}");
    }
    page.press(&["ctrl+a"]);
    assert_eq!(
        copied(&mut page),
        "Hello bold world\nsecond line\na link\nnothing"
    );
    page.mouse_down("a", (2.0, y + 80.0), false, 1);
    assert_eq!(copied(&mut page), "");
}
