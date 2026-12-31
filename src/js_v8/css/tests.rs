use std::cell::RefCell;
use std::rc::Rc;

use crate::blitz_document::BlitzDocument;
use crate::dom::NodePtr;
use crate::html::Parser;
use crate::identity::{Capabilities, Identity};
use crate::js_engine::JsRuntime;
use crate::js_v8::V8Runtime;

fn parse(html: &str) -> NodePtr {
    Parser::new(html).parse_document()
}

fn rendered(html: &str) -> (V8Runtime, Rc<RefCell<BlitzDocument>>, NodePtr) {
    let dom = parse(html);
    let identity = Identity::from_capabilities(Capabilities::sandboxed());
    let url = "https://example.com/";
    let document = BlitzDocument::try_from_dom(&dom, Some(url), &identity, 800, 600).unwrap();
    let document = Rc::new(RefCell::new(document));
    let mut runtime = V8Runtime::with_render_document(dom.clone(), Some(document.clone()));
    runtime
        .execute(
            "const color = id => getComputedStyle(document.getElementById(id)).color;
             const thrown = f => { try { f(); return 'nothing'; } catch (e) { return e.name; } };",
        )
        .unwrap();
    (runtime, document, dom)
}

const PAGE: &str = "<!DOCTYPE html><head><style id=s>#a { color: rgb(1, 1, 1) }</style></head>
<body><p id=a>a<p id=b>b<div id=host></div></body>";

#[track_caller]
fn check(runtime: &mut V8Runtime, script: &str, expected: &str) {
    assert_eq!(runtime.eval_to_string(script).as_deref(), Ok(expected));
}

#[test]
fn inserted_rules_apply() {
    let (mut rt, document, _) = rendered(PAGE);
    let script = "const { sheet } = document.getElementById('s');
        const index = sheet.insertRule('#b { color: rgb(2, 2, 2) }', 1);
        [index, sheet.cssRules.length, color('a'), color('b')].join()";
    check(&mut rt, script, "1,2,rgb(1, 1, 1),rgb(2, 2, 2)");
    rt.execute("sheet.insertRule('#a { color: rgb(3, 3, 3) !important }')")
        .unwrap();
    assert!(document.borrow().needs_repaint());
    check(&mut rt, "color('a')", "rgb(3, 3, 3)");
    rt.execute("sheet.deleteRule(0); sheet.deleteRule(1)")
        .unwrap();
    let script = "[sheet.cssRules.length, color('a'), color('b')].join()";
    check(&mut rt, script, "1,rgb(1, 1, 1),rgb(0, 0, 0)");
    let script = "[() => sheet.insertRule('#a {', 7), () => sheet.insertRule('nonsense'),
        () => sheet.deleteRule(1), () => sheet.insertRule()].map(thrown).join()";
    let errors = "IndexSizeError,SyntaxError,IndexSizeError,TypeError";
    check(&mut rt, script, errors);
}

#[test]
fn rules_in_other_rules_apply() {
    let (mut rt, ..) = rendered(PAGE);
    let script = "const { sheet } = document.getElementById('s');
        sheet.insertRule('@media screen { #a { color: rgb(4, 4, 4) } }', 1);
        const media = sheet.cssRules[1];
        media.insertRule('#b { color: rgb(5, 5, 5) }', 1);
        [color('a'), color('b'), media.conditionText, media.cssRules[1].parentRule === media,
            media.cssRules[1].parentStyleSheet === sheet].join('|')";
    check(
        &mut rt,
        script,
        "rgb(4, 4, 4)|rgb(5, 5, 5)|screen|true|true",
    );
    let script = "const inner = media.cssRules[0];
        media.media.mediaText = 'print';
        [color('a'), media.cssRules[0] === inner, inner.selectorText].join('|')";
    check(&mut rt, script, "rgb(1, 1, 1)|true|#a");
}

#[test]
fn the_objects_of_rules_stay_theirs() {
    let (mut rt, ..) = rendered(PAGE);
    let script = "const { sheet } = document.getElementById('s');
        const first = sheet.cssRules[0];
        sheet.insertRule('#b { color: rgb(2, 2, 2) }', 0);
        const second = sheet.cssRules[0];
        [first === sheet.cssRules[1], second !== first, first.selectorText, second.selectorText,
            sheet === document.getElementById('s').sheet, sheet.cssRules === sheet.rules].join()";
    check(&mut rt, script, "true,true,#a,#b,true,true");
    // One that was deleted is still a rule, but in no stylesheet
    let script = "sheet.deleteRule(0);
        second.style.color = 'red';
        [second.parentStyleSheet, second.cssText, second.style.color, color('b'),
            sheet.cssRules[0] === first].join('|')";
    check(&mut rt, script, "|#b { color: red; }|red|rgb(0, 0, 0)|true");
}

#[test]
fn declarations_of_a_rule_can_be_changed() {
    let (mut rt, ..) = rendered(PAGE);
    let script = "const { style } = document.getElementById('s').sheet.cssRules[0];
        style.color = 'rgb(6, 6, 6)';
        style.setProperty('margin-top', '3px', 'important');
        style.setProperty('--x', '1');
        style.backgroundColor = 'not a color';
        [color('a'), style.length, style[1], style.getPropertyPriority('margin-top'),
            style.marginTop, style.getPropertyValue('--x'), style.backgroundColor,
            style instanceof CSSStyleDeclaration, style.parentRule.style === style].join('|')";
    let expected = "rgb(6, 6, 6)|3|margin-top|important|3px|1||true|true";
    check(&mut rt, script, expected);
    let script = "style.removeProperty('color') + '|' + style.cssText + '|' + color('a')";
    let expected = "rgb(6, 6, 6)|margin-top: 3px !important; --x: 1;|rgb(0, 0, 0)";
    check(&mut rt, script, expected);
    let script = "style.parentRule.selectorText = '#b';
        style.parentRule.style = 'color: rgb(7, 7, 7)';
        color('a') + color('b')";
    check(&mut rt, script, "rgb(0, 0, 0)rgb(7, 7, 7)");
}

#[test]
fn adopted_stylesheets_apply_after_the_others() {
    let (mut rt, ..) = rendered(PAGE);
    let script = "const one = new CSSStyleSheet(), two = new CSSStyleSheet();
        one.replaceSync('#a { color: rgb(8, 8, 8) } #b { color: rgb(8, 8, 8) }');
        two.replaceSync('#a { color: rgb(9, 9, 9) }');
        document.adoptedStyleSheets.push(one);
        const before = color('a');
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, two];
        const late = document.createElement('style');
        late.textContent = '#a { color: rgb(1, 1, 1) }';
        document.head.append(late);
        [before, color('a'), color('b'), document.adoptedStyleSheets.length,
            document.adoptedStyleSheets[1] === two, document.styleSheets.length].join('|')";
    let expected = "rgb(8, 8, 8)|rgb(9, 9, 9)|rgb(8, 8, 8)|2|true|2";
    check(&mut rt, script, expected);
    let script = "one.insertRule('#b { color: rgb(1, 2, 3) }', 2);
        const inserted = color('b');
        two.disabled = true;
        const disabled = color('a');
        document.adoptedStyleSheets.pop();
        document.adoptedStyleSheets.length = 0;
        [inserted, disabled, color('a'), color('b')].join('|')";
    let expected = "rgb(1, 2, 3)|rgb(8, 8, 8)|rgb(1, 1, 1)|rgb(0, 0, 0)";
    check(&mut rt, script, expected);
    let script = "[() => document.adoptedStyleSheets.push(late.sheet),
        () => document.adoptedStyleSheets = [1], () => late.sheet.replaceSync('')]
        .map(thrown).join() + document.adoptedStyleSheets.length";
    check(
        &mut rt,
        script,
        "NotAllowedError,TypeError,NotAllowedError0",
    );
}

#[test]
fn shadow_trees_adopt_stylesheets() {
    let (mut rt, ..) = rendered(PAGE);
    let script = "const sheet = new CSSStyleSheet();
        sheet.replaceSync('p { color: rgb(8, 8, 8) }');
        const host = document.getElementById('host');
        const root = host.attachShadow({ mode: 'open' });
        root.innerHTML = '<p>x</p>';
        root.adoptedStyleSheets = [sheet];
        // Adopted while it isn't in the document
        const other = document.createElement('div');
        const loose = other.attachShadow({ mode: 'open' });
        loose.innerHTML = '<p>y</p>';
        loose.adoptedStyleSheets.push(sheet);
        document.body.append(other);
        const inside = root => getComputedStyle(root.firstChild).color;
        const colors = () => [inside(root), inside(loose), color('a')].join('|');
        colors()";
    check(&mut rt, script, "rgb(8, 8, 8)|rgb(8, 8, 8)|rgb(1, 1, 1)");
    let script = "sheet.cssRules[0].style.color = 'rgb(9, 9, 9)'; colors()";
    check(&mut rt, script, "rgb(9, 9, 9)|rgb(9, 9, 9)|rgb(1, 1, 1)");
    let script = "other.remove(); document.body.append(other); root.adoptedStyleSheets = [];
        colors()";
    check(&mut rt, script, "rgb(0, 0, 0)|rgb(9, 9, 9)|rgb(1, 1, 1)");
}

/// The page is made anew for the renderer when it lost track of a change.
#[test]
fn what_script_did_outlives_a_rebuild() {
    let (mut rt, document, dom) = rendered(PAGE);
    let script = "const { sheet } = document.getElementById('s');
        sheet.insertRule('#b { color: rgb(2, 2, 2) }', 1);
        const rule = sheet.cssRules[1];
        const adopted = new CSSStyleSheet();
        adopted.replaceSync('p { margin-top: 5px }');
        document.adoptedStyleSheets = [adopted];
        const root = document.getElementById('host').attachShadow({ mode: 'open' });
        root.innerHTML = '<p>x</p>';
        root.adoptedStyleSheets = [adopted];
        const all = () => [color('b'), getComputedStyle(root.firstChild).marginTop,
            getComputedStyle(document.getElementById('b')).marginTop].join('|');
        all()";
    check(&mut rt, script, "rgb(2, 2, 2)|5px|5px");
    for color in ["rgb(3, 3, 3)", "rgb(4, 4, 4)"] {
        assert!(document.borrow_mut().rebuild_from_dom(&dom));
        let script = format!(
            "const same = sheet === document.getElementById('s').sheet;
             rule.style.color = '{color}';
             adopted.cssRules[0].style.marginTop = '6px';
             same + all()"
        );
        let script = format!("{{ {} }}", script.replace("const same", "var same"));
        check(&mut rt, &script, &format!("true{color}|6px|6px"));
    }
}

#[test]
fn an_element_has_another_stylesheet_when_its_text_changes() {
    let (mut rt, ..) = rendered(PAGE);
    let script = "const element = document.getElementById('s');
        const { sheet } = element;
        const rule = sheet.cssRules[0];
        element.textContent = '#a { color: rgb(2, 2, 2) } #b { color: rgb(2, 2, 2) }';
        const next = element.sheet;
        sheet.insertRule('#a { color: red }');
        [sheet !== next, sheet.ownerNode, next.ownerNode === element, next.cssRules.length,
            rule.selectorText, color('a')].join('|')";
    check(&mut rt, script, "true||true|2||rgb(2, 2, 2)");
    let script = "element.remove();
        [element.sheet, document.styleSheets.length, document.styleSheets[0]].join('|')";
    check(&mut rt, script, "|0|");
}

#[test]
fn stylesheets_of_other_sites_are_not_readable() {
    let dom = parse("<link rel=stylesheet href='https://other.example/a.css'>");
    let identity = Identity::from_capabilities(Capabilities::sandboxed());
    let url = "https://example.com/";
    let document = BlitzDocument::try_from_dom(&dom, Some(url), &identity, 800, 600).unwrap();
    let document = Rc::new(RefCell::new(document));
    let mut rt = V8Runtime::with_render_document(dom, Some(document));
    // What the network refused is an empty stylesheet here
    let script = "const { sheet } = document.querySelector('link');
        const thrown = f => { try { f(); return 'nothing'; } catch (e) { return e.name; } };
        sheet ? [sheet.href, thrown(() => sheet.cssRules), thrown(() => sheet.insertRule('a {}')),
            thrown(() => sheet.deleteRule(0))].join() : 'none'";
    let errors = "SecurityError,SecurityError,SecurityError";
    let expected = format!("https://other.example/a.css,{errors}");
    check(&mut rt, script, &expected);
}

#[test]
fn windows_that_are_not_drawn_have_stylesheets() {
    let html = "<head><style>body { color: red; }</style>
        <link rel=stylesheet href=test.css></head>";
    let mut rt = V8Runtime::new(parse(html));
    // The other one isn't loaded, so there is no stylesheet yet
    let script = "const { styleSheets } = document;
        const [first] = styleSheets;
        const style = document.createElement('style');
        style.textContent = 'div { display: block }';
        const detached = style.sheet;
        document.head.appendChild(style);
        first.insertRule('a { color: blue }', 1);
        [first instanceof CSSStyleSheet, first instanceof StyleSheet, first.cssRules[0].selectorText,
            first.cssRules.length, detached, styleSheets.length, styleSheets === document.styleSheets,
            styleSheets.item(1) === style.sheet, styleSheets.item(2)].join('|')";
    check(&mut rt, script, "true|true|body|2||2|true|true|");
}

#[test]
fn rules_know_their_interface() {
    let mut rt = V8Runtime::new(crate::dom::Node::document(Vec::new()));
    let script = "const sheet = new CSSStyleSheet({ media: 'print' });
        sheet.insertRule('a { color: red }');
        sheet.insertRule('@keyframes k { from { top: 0 } to { top: 1px } }', 1);
        sheet.insertRule('@layer one, two;', 2);
        const [rule, keyframes, layers] = sheet.cssRules;
        const thrown = f => { try { f(); return 'nothing'; } catch (e) { return e.name; } };
        keyframes.appendRule('50% { top: 2px }');
        [rule instanceof CSSStyleRule, rule instanceof CSSRule, String(rule), rule.selectorText,
            rule.type, CSSRule.KEYFRAMES_RULE === keyframes.type, keyframes.name,
            keyframes.findRule('50%').style.top, keyframes.findRule('to').keyText,
            layers.nameList.length, sheet.media.mediaText, sheet.media.length,
            thrown(() => new CSSStyleRule()), thrown(() => CSSStyleSheet()),
            thrown(() => sheet.insertRule('@import \"x.css\"')),
            thrown(() => CSSRule.prototype.cssText)].join()";
    let expected = "true,true,[object CSSStyleRule],a,1,true,k,2px,100%,2,print,1,\
        TypeError,TypeError,SyntaxError,TypeError";
    check(&mut rt, script, expected);
}

#[test]
fn stylesheets_are_replaced_in_a_promise() {
    let mut rt = V8Runtime::new(parse("<style>a {}</style>"));
    rt.execute(
        "const log = [];
         const sheet = new CSSStyleSheet();
         sheet.replace('a {} b {}').then(it => log.push(it === sheet, it.cssRules.length));
         document.styleSheets[0].replace('').catch(e => log.push(e.name));",
    )
    .unwrap();
    check(&mut rt, "log.join()", "true,2,NotAllowedError");
}
