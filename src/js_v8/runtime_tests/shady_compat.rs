use super::{blank_dom, test_identity};
use crate::blitz_document::BlitzDocument;
use crate::js_engine::EventLoopScheduler;
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn v8_shadydom_logical_roots_and_stamps_are_not_adopted_or_redirected() {
    let dom = blank_dom();
    let identity = test_identity();
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &identity, 800, 600)
            .expect("render document should build"),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc.clone()));

    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                let connected = 0;
                class XShadyChild extends HTMLElement {
                    connectedCallback() { connected++; }
                }
                customElements.define('x-shady-child', XShadyChild);

                const host = document.createElement('x-shady-host');
                document.body.appendChild(host);

                const logicalRoot = document.createDocumentFragment();
                const child = document.createElement('x-shady-child');
                child.__dataHost = host;
                logicalRoot.appendChild(child);
                host.root = logicalRoot;
                __aurora.__aurora_track_custom_element__(child);

                const shadyAttachType = typeof host.__shady_attachShadow;

                const shadowHost = document.createElement('div');
                document.body.appendChild(shadowHost);
                const nativeRoot = shadowHost.attachShadow({ mode: 'open' });
                const lightText = document.createTextNode('light');
                Node.prototype.appendChild.call(shadowHost, lightText);

                return [
                    shadyAttachType,
                    host.shadowRoot === null,
                    logicalRoot.host === undefined,
                    child.parentNode === logicalRoot,
                    connected,
                    lightText.parentNode === shadowHost,
                    nativeRoot.childNodes.length,
                ].join('|');
            })()"#
        ),
        Ok("undefined|true|true|true|0|true|0".to_string())
    );
    runtime.tick(crate::clock::now());
    assert_eq!(
        runtime
            .eval_to_string("document.querySelector('x-shady-host').root.firstChild.isConnected"),
        Ok("false".to_string())
    );
    render_doc.borrow().validate_mirror_integrity().unwrap();
}
