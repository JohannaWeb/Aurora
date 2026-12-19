//! Document's tree accessors and factories on `Document.prototype`.

use crate::html::Parser;
use crate::js_v8::V8Runtime;

#[test]
fn document_tree_members_are_live_prototype_members() {
    let dom = Parser::new(
        "<html><head><title>  First \n title </title></head><body><p id='p'></p></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const names = ['documentElement', 'body', 'head', 'title', 'defaultView',
                    'getElementById', 'createElement', 'createTextNode', 'createComment',
                    'elementFromPoint', 'addEventListener', 'dispatchEvent'];
                const own = names.filter(n => Object.prototype.hasOwnProperty.call(document, n));
                const before = document.title;
                const p = document.getElementById('p').localName;
                document.title = 'Second';
                const titleText = document.querySelector('title').textContent;
                const oldBody = document.body;
                const body = document.createElement('BODY');
                document.documentElement.replaceChild(body, oldBody);
                return [own.join(), before, document.title, titleText,
                    document.body === body, document.head.localName,
                    document.defaultView === window, p, document.createElement.length,
                    document.createComment('c').nodeType,
                    Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.name].join('|');
            })()"#
        ),
        Ok("|First title|Second|Second|true|head|true|p|1|8|get body".to_string())
    );
}

#[test]
fn setting_title_without_title_element_creates_one_in_head() {
    let dom = Parser::new("<html><head></head><body></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            "document.title = 'Made'; [document.title, document.head.firstChild.localName].join('|')"
        ),
        Ok("Made|title".to_string())
    );
}

#[test]
fn document_state_and_script_members_live_on_document_prototype() {
    let dom =
        Parser::new("<html><head></head><body><input name='q'></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const names = ['readyState', 'currentScript', 'hidden', 'visibilityState',
                    'compatMode', 'characterSet', 'contentType', 'referrer', 'scrollingElement',
                    'implementation', 'createElementNS', 'createDocumentFragment', 'importNode',
                    'createEvent', 'createRange', 'createTreeWalker', 'createNodeIterator',
                    'getElementsByName', 'write', 'hasFocus', 'getSelection'];
                const own = names.filter(n => Object.prototype.hasOwnProperty.call(document, n));
                const missing = names.filter(n => !(n in Document.prototype));
                return [own.join(), missing.join(), document.readyState, document.currentScript,
                    document.visibilityState, document.characterSet,
                    document.scrollingElement === document.documentElement,
                    document.implementation === document.implementation,
                    document.createTreeWalker.length, document.createTreeWalker.name,
                    document.getElementsByName('q').length].join('|');
            })()"#
        ),
        Ok("||loading||visible|UTF-8|true|true|1|createTreeWalker|1".to_string())
    );
}

#[test]
fn fullscreen_style_sheets_fonts_and_timeline_live_on_document_prototype() {
    let dom =
        Parser::new("<html><head><style>p{}</style></head><body></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const names = ['onfullscreenchange', 'fullscreenEnabled', 'fullscreenElement',
                    'fullscreen', 'exitFullscreen', 'webkitExitFullscreen', 'styleSheets', 'fonts',
                    'timeline'];
                const own = names.filter(n => Object.prototype.hasOwnProperty.call(document, n));
                const handler = () => {};
                document.onfullscreenchange = handler;
                return [own.join(), document.onfullscreenchange === handler,
                    document.onfullscreenerror, document.fullscreenElement,
                    document.styleSheets.length, document.fonts === document.fonts,
                    typeof document.timeline.currentTime, document.exitFullscreen.name,
                    Object.getOwnPropertyDescriptor(Document.prototype, 'styleSheets').get.name].join('|');
            })()"#
        ),
        Ok("|true|||1|true|number|exitFullscreen|get styleSheets".to_string())
    );
}

#[test]
fn global_attributes_and_aria_reflect_markup() {
    let dom = Parser::new(
        "<html><body><div id='p' translate='no' contenteditable><span id='s' title='t' dir='RTL' aria-label='x' slot='a'></span></div><img id='i'></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const s = document.getElementById('s'), i = document.getElementById('i');
                const out = [s.title, s.dir, s.ariaLabel, s.ariaHidden, s.slot, s.translate,
                    s.isContentEditable, s.contentEditable, i.draggable, s.draggable, s.spellcheck,
                    typeof s.baseURI];
                s.ariaLabel = null; s.hidden = true; s.inert = true; s.nonce = 'n';
                out.push(s.hasAttribute('aria-label'), s.hasAttribute('inert'), s.getAttribute('nonce'));
                try { s.contentEditable = 'bogus'; } catch (e) { out.push(e.name); }
                out.push(Object.getOwnPropertyNames(s).filter(n => n !== 'shadowRoot').length,
                    'ariaLabel' in Element.prototype, 'title' in HTMLElement.prototype);
                return out.join('|');
            })()"#
        ),
        Ok("t|rtl|x||a|false|true|inherit|true|false|true|string|false|true|n|SyntaxError|0|true|true".to_string())
    );
}

#[test]
fn parser_scripts_run_as_document_current_script() {
    use crate::js_engine::JsRuntime;
    let dom = Parser::new("<html><head><script id='s1'></script></head><body></body></html>")
        .parse_document();
    let script = crate::js_v8::tree::traversal::find_by_id(&dom, "s1").expect("script element");
    let mut runtime = V8Runtime::new(dom);
    runtime.set_current_script(Some(&script));
    let during = runtime.eval_to_string(
        "[document.currentScript.id, document.currentScript === document.getElementById('s1')].join('|')",
    );
    runtime.set_current_script(None);
    assert_eq!(during, Ok("s1|true".to_string()));
    assert_eq!(
        runtime.eval_to_string("String(document.currentScript)"),
        Ok("null".to_string())
    );
}
