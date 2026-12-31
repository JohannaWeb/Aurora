use crate::html::Parser;
use crate::js_v8::V8Runtime;

fn eval(html: &str, script: &str) -> Result<String, String> {
    V8Runtime::new(Parser::new(html).parse_document()).eval_to_string(script)
}

/// What jQuery 3 does as it starts; with the page's own document it wiped the page.
#[test]
fn a_new_document_is_not_the_page() {
    assert_eq!(
        eval(
            "<html><head><title>page</title></head><body><p>text</p></body></html>",
            r#"(() => {
                const body = document.implementation.createHTMLDocument('').body;
                body.innerHTML = '<form></form><form></form>';
                return [body.childNodes.length, document.body.innerHTML, document.title].join('|');
            })()"#
        ),
        Ok("2|<p>text</p>|page".to_string())
    );
}

#[test]
fn a_new_document_has_its_own_tree_and_state() {
    assert_eq!(
        eval(
            "<html><head></head><body><p id=p></p></body></html>",
            r#"(() => {
                const made = document.implementation.createHTMLDocument('a  b');
                const p = made.body.appendChild(made.createElement('p'));
                p.id = 'made';
                const events = [];
                made.addEventListener('x', () => events.push('made'));
                document.addEventListener('x', () => events.push('page'));
                window.addEventListener('x', () => events.push('window'));
                p.dispatchEvent(new Event('x', { bubbles: true }));
                return [
                    made instanceof HTMLDocument, made.nodeType, made.documentElement.outerHTML,
                    made.title, p.ownerDocument === made, p.isConnected, p.getRootNode() === made,
                    made.ownerDocument, made.getElementById('made') === p, made.getElementById('p'),
                    document.getElementById('made'), made.URL, made.readyState, made.defaultView,
                    made.cookie, made.hidden, made.elementFromPoint(1, 1), events,
                    document.implementation.createHTMLDocument().head.childNodes.length,
                ].join('|');
            })()"#
        ),
        Ok(concat!(
            "true|9|<html><head><title>a  b</title></head><body><p id=\"made\"></p></body></html>|",
            "a b|true|true|true||true|||about:blank|complete|||true||made|0"
        )
        .to_string())
    );
}

#[test]
fn dom_implementation_is_a_native_interface() {
    assert_eq!(
        eval(
            "<html><body></body></html>",
            r#"(() => {
                const it = document.implementation;
                const made = it.createHTMLDocument('');
                const errors = [() => new DOMImplementation(),
                    () => it.createHTMLDocument.call({}),
                    () => it.createHTMLDocument({ toString() { throw new RangeError(); } }),
                ].map(f => { try { f(); return 'none'; } catch (e) { return e.name; } });
                return [it instanceof DOMImplementation, String(it), it === document.implementation,
                    made.implementation === it, it.hasFeature(), Object.keys(it).length,
                    Object.keys(DOMImplementation.prototype), errors].join('|');
            })()"#
        ),
        Ok(concat!(
            "true|[object DOMImplementation]|true|false|true|0|",
            "createHTMLDocument,createDocumentType,hasFeature|TypeError,TypeError,RangeError"
        )
        .to_string())
    );
}

/// Sites clean untrusted markup in such a document, so nothing in it may run.
#[test]
fn nothing_runs_in_a_new_document_until_it_is_in_the_page() {
    assert_eq!(
        eval(
            "<html><body></body></html>",
            r#"(() => {
                const log = [];
                globalThis.ran = () => log.push('script');
                customElements.define('x-a', class extends HTMLElement {
                    constructor() { super(); log.push('constructed'); }
                    connectedCallback() { log.push('connected'); }
                });
                const made = document.implementation.createHTMLDocument('');
                made.body.innerHTML = '<x-a></x-a><video src="a.mp4"></video>';
                const element = made.querySelector('x-a'), video = made.querySelector('video');
                const script = made.createElement('script');
                script.textContent = 'ran()';
                made.body.appendChild(script);
                log.push('moved', video.networkState);
                document.body.append(element);
                document.body.append(script);
                log.push(element.ownerDocument === document, made.body.childNodes.length);
                made.adoptNode(element);
                log.push(element.parentNode, document.body.childNodes.length);
                return log.join();
            })()"#
        ),
        Ok("moved,0,constructed,connected,script,true,1,,1".to_string())
    );
}

/// An element that is custom already stays so in another document.
#[test]
fn a_custom_element_hears_about_a_new_document() {
    assert_eq!(
        eval(
            "<html><body></body></html>",
            r#"(() => {
                const log = [];
                customElements.define('x-a', class extends HTMLElement {
                    connectedCallback() { log.push('connected'); }
                    disconnectedCallback() { log.push('disconnected'); }
                });
                const made = document.implementation.createHTMLDocument('');
                const element = document.createElement('x-a');
                made.body.append(element);
                element.remove();
                const host = made.createElement('div');
                made.body.append(host);
                host.attachShadow({ mode: 'closed' }).append(element);
                host.remove();
                const plain = made.createElement('x-a');
                plain.remove();
                made.body.innerHTML = '<x-a></x-a>';
                made.body.textContent = '';
                return log.join();
            })()"#
        ),
        Ok("connected,disconnected,connected,disconnected".to_string())
    );
}

#[test]
fn a_page_has_the_doctype_it_was_written_with() {
    assert_eq!(
        eval(
            "<!-- a --><!DOCTYPE HTML PUBLIC \"-//W3C//DTD HTML 4.01//EN\" \"strict.dtd\"><body></body>",
            r#"(() => {
                const it = document.doctype;
                return [it.name, it.publicId, it.systemId, it.nodeType, it.nodeName, it.nodeValue,
                    it.textContent, it instanceof DocumentType, it === document.childNodes[1],
                    it.parentNode === document, it.ownerDocument === document,
                    it.nextSibling === document.documentElement, String(it),
                    it.isEqualNode(it.cloneNode()), it.childNodes.length].join('|');
            })()"#
        ),
        Ok(concat!(
            "html|-//W3C//DTD HTML 4.01//EN|strict.dtd|10|html|||true|true|",
            "true|true|true|[object DocumentType]|true|0"
        )
        .to_string())
    );
    let without = eval("<body></body>", "String(document.doctype)");
    assert_eq!(without, Ok("null".to_string()));
}

#[test]
fn doctypes_can_be_made_and_belong_in_documents_only() {
    assert_eq!(
        eval(
            "<!DOCTYPE html><html><body></body></html>",
            r#"(() => {
                const make = (...args) => document.implementation.createDocumentType(...args);
                const it = make('svg', 'p', 's');
                const errors = [() => make('a b', '', ''), () => make('a>', '', ''), () => make('a', 'b'),
                    () => document.body.append(it), () => it.appendChild(document.createElement('p')),
                    () => document.append('text'),
                ].map(f => { try { f(); return 'none'; } catch (e) { return e.name; } });
                document.doctype.replaceWith(it);
                const made = document.implementation.createHTMLDocument('').doctype;
                const all = [document.doctype === it, document.childNodes.length, made.name, errors];
                it.remove();
                return [...all, document.doctype, it.parentNode].join('|');
            })()"#
        ),
        Ok(concat!(
            "true|2|html|InvalidCharacterError,InvalidCharacterError,TypeError,",
            "HierarchyRequestError,HierarchyRequestError,HierarchyRequestError||"
        )
        .to_string())
    );
}
