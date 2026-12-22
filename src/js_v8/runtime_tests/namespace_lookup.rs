use super::V8Runtime;
use crate::html::Parser;

#[test]
fn v8_nodes_look_up_namespaces() {
    let dom = Parser::new(
        "<html><body><p>text</p><svg xmlns='http://www.w3.org/2000/svg' \
         xmlns:xlink='http://www.w3.org/1999/xlink'><path></path></svg></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const HTML = 'http://www.w3.org/1999/xhtml', SVG = 'http://www.w3.org/2000/svg';
            const XLINK = 'http://www.w3.org/1999/xlink', XMLNS = 'http://www.w3.org/2000/xmlns/';
            const text = document.querySelector('p').firstChild;
            const path = document.querySelector('path');
            const loose = document.createTextNode('x');
            const fragment = document.createDocumentFragment();
            const out = [
                [document, text, path, loose, fragment].map(n => n.isDefaultNamespace(HTML)),
                [document, text, path, loose, fragment].map(n => n.isDefaultNamespace(null)),
                [path.isDefaultNamespace(SVG), text.isDefaultNamespace('')],
                [path.lookupNamespaceURI('xlink') === XLINK, text.lookupNamespaceURI('xlink'),
                    path.lookupNamespaceURI('') === SVG, document.lookupNamespaceURI('xmlns') === XMLNS,
                    fragment.lookupNamespaceURI('xml')].map(String),
                [path.lookupPrefix(XLINK), path.lookupPrefix(SVG), path.lookupPrefix(null)].map(String),
            ];
            const p = text.parentNode;
            // Only an attribute in the XMLNS namespace is a declaration.
            p.setAttribute('xmlns:a', 'A');
            out.push([String(text.lookupNamespaceURI('a'))]);
            p.removeAttribute('xmlns:a');
            p.setAttributeNS(XMLNS, 'xmlns:a', 'A');
            out.push([text.lookupNamespaceURI('a'), text.lookupPrefix('A')]);
            return out.map(group => group.join()).join(' | ');
        })()"#
        ),
        Ok([
            "true,true,false,false,false",
            "false,false,false,true,true",
            "true,false",
            "true,null,true,true,null",
            "xlink,null,null",
            "null",
            "A,a",
        ]
        .join(" | "))
    );
}
