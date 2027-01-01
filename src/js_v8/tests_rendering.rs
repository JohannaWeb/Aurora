use std::cell::RefCell;
use std::rc::Rc;

use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::identity::{Capabilities, Identity, IdentityKind};
use crate::js_engine::JsRuntime;

use super::V8Runtime;

fn test_identity() -> Identity {
    Identity::new(
        "did:aurora:rendering".to_string(),
        "rendering".to_string(),
        IdentityKind::Human,
        Capabilities::sandboxed(),
    )
}

#[test]
fn moves_fragments_replacements_and_slots_are_shown_as_if_built_anew() {
    let dom = Parser::new("<html><body><div id='root'></div></body></html>").parse_document();
    let page = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(page.clone()));

    let scripts = [
        // Fragment insertion
        r#"
        var root = document.getElementById('root');
        var frag = document.createDocumentFragment();
        var a = document.createElement('section'); a.id = 'a'; a.textContent = 'A';
        var b = document.createElement('section'); b.id = 'b'; b.textContent = 'B';
        var c = document.createElement('section'); c.id = 'c'; c.textContent = 'C';
        frag.appendChild(a); frag.appendChild(b); frag.appendChild(c);
        root.appendChild(frag);
        "#,
        // Sibling move + self-insertBefore + self-replaceChild + sibling replaceChild
        r#"
        root.insertBefore(c, a);
        root.insertBefore(a, a);
        root.replaceChild(b, b);
        var d = document.createElement('article'); d.id = 'd'; d.setAttribute('data-k', '1');
        root.replaceChild(d, c);
        "#,
        // replaceChildren
        r#"
        var host = document.createElement('div'); host.id = 'host';
        var s1 = document.createElement('span'); s1.setAttribute('slot', 'top'); s1.textContent = 'one';
        var s2 = document.createElement('span'); s2.setAttribute('slot', 'bottom'); s2.textContent = 'two';
        host.replaceChildren(s1, s2);
        root.replaceChildren(host);
        "#,
        // Shadow root + slot reassignment
        r#"
        var sr = host.attachShadow({ mode: 'open' });
        var slotTop = document.createElement('slot'); slotTop.setAttribute('name', 'top');
        var slotBot = document.createElement('slot'); slotBot.setAttribute('name', 'bottom');
        sr.appendChild(slotTop); sr.appendChild(slotBot);
        s1.setAttribute('slot', 'bottom');
        s2.setAttribute('slot', 'top');
        "#,
    ];

    for script in scripts {
        runtime.execute(script).unwrap();
        page.borrow_mut().assert_same_when_rebuilt();
    }
}

#[test]
fn custom_element_disconnect_and_reconnect_stamps_only_once() {
    let dom = Parser::new("<html><body><div id='a'></div><div id='b'></div></body></html>")
        .parse_document();
    let page = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(page.clone()));

    let result = runtime.eval_to_string(
        r#"(() => {
            class SingleStampEl extends HTMLElement {
                constructor() {
                    super();
                    this._stamped = false;
                    this.connectCount = 0;
                    this.disconnectCount = 0;
                }
                connectedCallback() {
                    this.connectCount++;
                    if (!this._stamped) {
                        this._stamped = true;
                        const span = document.createElement('span');
                        span.textContent = 'stamped';
                        this.appendChild(span);
                    }
                }
                disconnectedCallback() {
                    this.disconnectCount++;
                }
            }
            customElements.define('single-stamp-el', SingleStampEl);
            const el = document.createElement('single-stamp-el');
            const a = document.getElementById('a');
            const b = document.getElementById('b');
            a.appendChild(el);
            a.removeChild(el);
            b.appendChild(el);
            return [el.connectCount, el.disconnectCount, el.childNodes.length].join('|');
        })()"#,
    );
    assert_eq!(result, Ok("2|1|1".to_string()));
    page.borrow_mut().assert_same_when_rebuilt();
}

/// What was clicked is no attribute, which script would see.
#[test]
fn a_checkbox_shows_its_state_without_an_attribute() {
    let html = "<!DOCTYPE html><style>input:checked + p { height: 50px }
        p { height: 10px; margin: 0 }</style>
        <input type=checkbox id=box><p></p><input type=radio name=r checked><p></p>
        <input type=radio name=r id=other><p></p><input id=text value=words><p></p>";
    let dom = Parser::new(html).parse_document();
    let page = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(page.clone()));
    let mut state = |script: &str| {
        let all = "[...document.querySelectorAll('p')].map(it => it.offsetHeight).join(' ')
            + ' ' + box.hasAttribute('checked')";
        let result = runtime.eval_to_string(&format!("{script}; {all}")).unwrap();
        page.borrow_mut().assert_same_when_rebuilt();
        result
    };
    assert_eq!(
        state("var box = document.getElementById('box')"),
        "10 50 10 10 false"
    );
    assert_eq!(state("box.click()"), "50 50 10 10 false");
    assert_eq!(state("other.checked = true"), "50 10 50 10 false");
    // The attribute no longer matters once it was clicked
    assert_eq!(state("box.setAttribute('checked', '')"), "50 10 50 10 true");
    assert_eq!(state("box.removeAttribute('checked')"), "50 10 50 10 false");
    assert_eq!(state("box.click()"), "10 10 50 10 false");
    // A text field has nothing to check, and keeps its text
    assert_eq!(state("text.checked = true"), "10 10 50 10 false");
    assert_eq!(runtime.eval_to_string("text.value"), Ok("words".into()));
}
