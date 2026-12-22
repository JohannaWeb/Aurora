use super::{V8Runtime, blank_dom};
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime};

#[test]
fn v8_attributes_differ_by_namespace() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const el = document.createElement('p');
            el.setAttribute('X', 'first');
            el.setAttributeNS('foo', 'x', 'second');
            const read = () => [el.getAttribute('x'), el.getAttributeNS(null, 'x'),
                el.getAttributeNS('', 'x'), el.getAttributeNS('foo', 'x'),
                el.hasAttributeNS('bar', 'x')].join();
            const out = [read()];
            el.removeAttribute('x');
            out.push(read());
            el.setAttribute('x', 'changed');
            out.push(read());
            el.removeAttributeNS('foo', 'x');
            out.push(read(), el.hasAttributes());
            el.setAttributeNS('a', 'foo:bar', 'X');
            el.setAttributeNS('a', 'quux:bar', 'Y');
            out.push(el.outerHTML);
            return out.join(' | ');
        })()"#
        ),
        Ok([
            "first,first,first,second,false",
            "second,,,second,false",
            "changed,,,changed,false",
            ",,,,false",
            "false",
            "<p foo:bar=\"Y\"></p>"
        ]
        .join(" | "))
    );
}

#[test]
fn v8_attribute_names_are_validated() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const el = document.createElement('p');
            const XML = 'http://www.w3.org/XML/1998/namespace';
            const XMLNS = 'http://www.w3.org/2000/xmlns/';
            const name = run => { try { run(); return 'ok'; } catch (e) { return e.name; } };
            return [
                () => el.setAttribute('', 1), () => el.setAttribute('a b', 1),
                () => el.setAttribute('invalid^Name', 1), () => el.toggleAttribute('a=b'),
                () => el.setAttributeNS('a', 'b:', 1), () => el.setAttributeNS('a', ':b', 1),
                () => el.setAttributeNS(null, 'a:b', 1), () => el.setAttributeNS('a', 'xml:b', 1),
                () => el.setAttributeNS(XML, 'a:b', 1), () => el.setAttributeNS('a', 'xmlns', 1),
                () => el.setAttributeNS(XMLNS, 'a:b', 1), () => el.setAttributeNS(XMLNS, 'xmlns:b', 1),
            ].map(name).join();
        })()"#
        ),
        Ok("InvalidCharacterError,InvalidCharacterError,ok,InvalidCharacterError,\
            InvalidCharacterError,InvalidCharacterError,NamespaceError,NamespaceError,ok,\
            NamespaceError,NamespaceError,ok"
            .into())
    );
}

#[test]
fn v8_parsed_foreign_attributes_and_observers_report_the_namespace() {
    let dom = Parser::new(
        "<html><body><svg viewBox='0 0 1 1'><use xlink:href='#a'></use></svg></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);
    runtime
        .execute(
            r#"
            const XLINK = 'http://www.w3.org/1999/xlink';
            const use = document.querySelector('use');
            globalThis.out = [use.getAttribute('xlink:href'), use.getAttributeNS(XLINK, 'href'),
                use.getAttribute('href'), document.querySelector('svg').getAttribute('viewBox'),
                document.querySelectorAll('[href]').length,
                document.querySelectorAll('[*|href$=a]').length];
            customElements.define('x-seen', class extends HTMLElement {
                static observedAttributes = ['href'];
                attributeChangedCallback(...args) { out.push(args.join('/')); }
            });
            const seen = document.createElement('x-seen');
            seen.setAttributeNS(XLINK, 'xlink:href', 'one');
            seen.setAttribute('href', 'two');
            new MutationObserver(records => {
                for (const r of records) out.push([r.attributeName, r.attributeNamespace, r.oldValue]);
            }).observe(use, { attributes: true, attributeOldValue: true });
            use.setAttributeNS(XLINK, 'href', '#b');
            use.id = 'i';
            "#,
        )
        .unwrap();
    assert!(runtime.deliver_mutation_records());
    assert_eq!(
        runtime.eval_to_string("out.map(String).join(' | ')"),
        Ok([
            "#a",
            "#a",
            "null",
            "0 0 1 1",
            "0",
            "1",
            "href//one/http://www.w3.org/1999/xlink",
            "href//two/",
            "href,http://www.w3.org/1999/xlink,#a",
            "id,,",
        ]
        .join(" | "))
    );
}
