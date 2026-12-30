use super::{V8Runtime, blank_dom};
use crate::html::Parser;
use crate::js_engine::NavigationHost;

fn eval(html: &str, script: &str) -> Result<String, String> {
    V8Runtime::new(Parser::new(html).parse_document()).eval_to_string(script)
}

#[test]
fn the_body_has_handlers_of_the_window() {
    assert_eq!(
        eval(
            "<html><body onload='log.push(this === window, event.type)' onclick='log.push(this.localName)'></body></html>",
            r#"(() => {
                globalThis.log = [];
                const same = [document.body.onload === window.onload, typeof window.onload,
                    window.onload.name, window.onclick];
                window.dispatchEvent(new Event('load'));
                document.body.dispatchEvent(new Event('load'));
                document.body.click();
                document.body.onload = null;
                window.dispatchEvent(new Event('load'));
                document.body.setAttribute('onload', 'log.push("changed")');
                window.dispatchEvent(new Event('load'));
                document.body.removeAttribute('onload');
                return [same, log, window.onload].join('|');
            })()"#
        ),
        Ok("true,function,onload,|true,load,body,changed|".to_string())
    );
}

/// Names mean what they do in the element, its form and the document, in that order.
#[test]
fn an_attribute_becomes_the_handler_of_its_element() {
    assert_eq!(
        eval(
            "<html><head><title>T</title></head><body><form id=f action='/a'><button id=b type=button value=v onclick='log.push(id, value, ofForm, title, forms.length, this === b)'></button></form></body></html>",
            r#"(() => {
                globalThis.log = []; globalThis.value = 'global'; globalThis.id = 'global';
                const button = document.getElementById('b');
                button.title = 'tip'; document.getElementById('f').ofForm = true;
                const handler = button.onclick;
                button.click();
                button.onclick = () => log.push('set');
                button.click();
                button.setAttribute('onclick', 'log.push(arguments.length)');
                button.click();
                button.onclick = null;
                button.click();
                return [typeof handler, handler.name, handler.length, log, button.onclick,
                    document.createElement('p').onclick].join('|');
            })()"#
        ),
        Ok("function|onclick|1|b,v,true,tip,1,true,set,1||".to_string())
    );
}

#[test]
fn a_broken_handler_is_reported_and_an_inert_one_never_runs() {
    assert_eq!(
        eval(
            "<html><body><p id=p onclick='('></p></body></html>",
            r#"(() => {
                globalThis.log = [];
                window.addEventListener('error', e => log.push(e.error.name));
                document.getElementById('p').click();
                const made = document.implementation.createHTMLDocument('').body;
                made.innerHTML = '<p onclick="log.push(1)"></p>';
                made.firstChild.click();
                const contents = document.createElement('template');
                contents.innerHTML = '<p onclick="log.push(2)"></p>';
                contents.content.firstChild.click();
                document.body.append(made.firstChild);
                document.body.lastChild.click();
                return log.join('|');
            })()"#
        ),
        Ok("SyntaxError|1".to_string())
    );
}

#[test]
fn a_frame_without_scripts_has_no_inline_handlers() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://frames.test/");
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const frame = document.createElement('iframe');
                frame.sandbox = 'allow-same-origin';
                frame.srcdoc = '<body onload="parent.ran = 1"><p onclick="parent.ran = 2"></p>';
                document.body.append(frame);
                const inside = frame.contentDocument.querySelector('p');
                inside.click();
                frame.contentWindow.dispatchEvent(new frame.contentWindow.Event('load'));
                return [inside.onclick, frame.contentWindow.onload, globalThis.ran].join('|');
            })()"#
        ),
        Ok("||".to_string())
    );
}
