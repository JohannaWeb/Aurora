use super::blank_dom;
use crate::html::Parser;
use crate::js_engine::JsRuntime;
use crate::js_v8::V8Runtime;

#[test]
fn v8_supports_dom_queries() {
    let dom =
        Parser::new("<html><body><div id='mydiv' class='foo'>Hello</div><p>Para</p></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);

    // getElementById
    runtime
        .execute("globalThis.el = document.getElementById('mydiv')")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.el.tagName"),
        Ok("DIV".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.el.id"),
        Ok("mydiv".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.el.className"),
        Ok("foo".to_string())
    );

    // getElementsByTagName
    runtime
        .execute("globalThis.paras = document.getElementsByTagName('p')")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.paras.length"),
        Ok("1".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.paras[0].tagName"),
        Ok("P".to_string())
    );

    // querySelector
    runtime
        .execute("globalThis.q = document.querySelector('.foo')")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.q.id"),
        Ok("mydiv".to_string())
    );
}

#[test]
fn v8_supports_extended_dom_methods() {
    let dom =
        Parser::new("<html><body><div id='parent'><div id='child'></div></div></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);

    // querySelectorAll
    assert_eq!(
        runtime.eval_to_string("document.querySelectorAll('div').length"),
        Ok("2".to_string())
    );

    // parentNode, firstChild, lastChild
    runtime.execute("globalThis.child = document.getElementById('child'); globalThis.parent = document.getElementById('parent');").unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.child.parentNode === globalThis.parent"),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.parent.firstChild === globalThis.child"),
        Ok("true".to_string())
    );

    // matches and closest
    assert_eq!(
        runtime.eval_to_string("globalThis.child.matches('#child')"),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.child.closest('#parent') === globalThis.parent"),
        Ok("true".to_string())
    );

    // appendChild
    runtime.execute("globalThis.newDiv = document.createElement('div'); globalThis.newDiv.id = 'new-div'; globalThis.parent.appendChild(globalThis.newDiv);").unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.parent.querySelectorAll('div').length"),
        Ok("2".to_string())
    ); // parent has #child and #new-div
    assert_eq!(
        runtime.eval_to_string("document.querySelectorAll('div').length"),
        Ok("3".to_string())
    );

    // getAttribute / setAttribute
    runtime
        .execute("globalThis.newDiv.setAttribute('data-test', 'v8')")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.getAttribute('data-test')"),
        Ok("v8".to_string())
    );

    // removeChild
    runtime
        .execute("globalThis.parent.removeChild(globalThis.child)")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.parent.querySelectorAll('div').length"),
        Ok("1".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.parent.firstChild.id"),
        Ok("new-div".to_string())
    );

    // textContent
    runtime
        .execute("globalThis.newDiv.appendChild(document.createTextNode('Hello Text'))")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.textContent"),
        Ok("Hello Text".to_string())
    );

    // innerHTML
    runtime
        .execute("globalThis.newDiv.innerHTML = '<span>Nested</span>'")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.querySelectorAll('span').length"),
        Ok("1".to_string())
    );

    // classList
    runtime
        .execute("globalThis.newDiv.classList.add('my-class');")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.classList.contains('my-class')"),
        Ok("true".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.className"),
        Ok("my-class".to_string())
    );
    runtime
        .execute("globalThis.newDiv.classList.remove('my-class');")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.classList.contains('my-class')"),
        Ok("false".to_string())
    );

    // style
    runtime
        .execute("globalThis.newDiv.style.color = 'red';")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.style.color"),
        Ok("red".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.getAttribute('style')"),
        Ok("color: red".to_string())
    );
    runtime
        .execute("globalThis.newDiv.style.backgroundColor = 'blue';")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.style.backgroundColor"),
        Ok("blue".to_string())
    );
    assert_eq!(
        runtime.eval_to_string("globalThis.newDiv.style.getPropertyValue('background-color')"),
        Ok("blue".to_string())
    );
}

#[test]
fn v8_supports_youtube_relevant_element_navigation_surface() {
    let dom = Parser::new(
        "<html><body><section id='root'>text<span id='a'></span><em id='b'></em></section></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const root = document.getElementById('root');
            const a = document.getElementById('a');
            const b = document.getElementById('b');
            [
                root.childElementCount,
                root.firstElementChild.id,
                root.lastElementChild.id,
                a.nextElementSibling.id,
                b.previousElementSibling.id,
                a.parentElement.id,
                root.hasChildNodes(),
                a.isConnected
            ].join('|')
            "#
        ),
        Ok("2|a|b|b|a|root|true|true".to_string())
    );
}

#[test]
fn v8_attributed_string_setup_props_tolerates_inherited_callable_style() {
    // Regression: YouTube's setUpProps reads every declared prop off
    // `rawProps` and throws "Function props must be configured as STATIC, not
    // SIGNAL." when a SIGNAL prop holds a Function. Our bootstrap installs a
    // callable fallback `style` on Object.prototype, so a `yt-attributed-string`
    // whose `rawProps` lacks an own `style` resolves `rawProps.style` to that
    // inherited callable and trips the check. The custom-element hook wraps
    // rawProps in a Proxy that neutralizes such inherited callables.
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            class YtAttributedString extends HTMLElement {
                // A non-function own style so normalizeAttributedStringProps
                // leaves rawProps.style resolving to the inherited callable.
                get style() { return { color: 'red' }; }
                connectedCallback() {
                    this.rawProps = this.rawProps || {};
                    this.setUpProps();
                    this.__setup_ok__ = true;
                }
                setUpProps() {
                    var config = { style: 1, data: 1 };
                    for (var name in config) {
                        if (this.rawProps[name] instanceof Function) {
                            throw new Error(
                                'Function props must be configured as STATIC, not SIGNAL.');
                        }
                    }
                }
            }
            customElements.define('yt-attributed-string', YtAttributedString);
            var el = document.createElement('yt-attributed-string');
            document.body.appendChild(el);
            return String(el.__setup_ok__ === true);
            })()
            "#
        ),
        Ok("true".to_string())
    );
}

#[test]
fn iframe_sandbox_is_a_token_list_with_supported_tokens() {
    let mut runtime = V8Runtime::new(blank_dom());
    let result = runtime.eval_to_string(
        r#"
        const frame = document.createElement('iframe');
        const div = document.createElement('div');
        const sandbox = frame.sandbox;
        const out = [
            'sandbox' in div,
            typeof Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, 'sandbox').set,
            sandbox instanceof DOMTokenList,
            sandbox.length,
            sandbox.supports('allow-top-navigation-by-user-activation'),
            sandbox.supports('ALLOW-POPUPS-TO-ESCAPE-SANDBOX'),
            sandbox.supports('allow-everything'),
        ];
        frame.sandbox.add('allow-scripts');
        out.push(frame.getAttribute('sandbox'), frame.sandbox.contains('allow-scripts'));
        frame.sandbox = 'allow-forms allow-modals';
        out.push(frame.getAttribute('sandbox'), frame.sandbox.length, div.className === '');
        let thrown = 'none';
        try { div.classList.supports('a'); } catch (e) { thrown = e.name; }
        out.push(thrown);
        out.join('|')
        "#,
    );
    assert_eq!(
        result,
        Ok(
            "false|function|true|0|true|true|false|allow-scripts|true|allow-forms allow-modals|2|true|TypeError"
                .to_string()
        )
    );
}
