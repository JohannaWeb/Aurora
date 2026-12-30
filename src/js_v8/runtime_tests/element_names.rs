//! Elements know their namespace, prefix and local name.

use super::V8Runtime;
use crate::html::Parser;

fn eval(html: &str, script: &str) -> String {
    let mut runtime = V8Runtime::new(Parser::new(html).parse_document());
    let script = format!(
        "(() => {{
            const HTML = 'http://www.w3.org/1999/xhtml', SVG = 'http://www.w3.org/2000/svg';
            const create = (ns, name) => document.createElementNS(ns, name);
            const kind = el => Object.prototype.toString.call(el).slice(8, -1);
            {script}
        }})()"
    );
    runtime.eval_to_string(&script).expect("script runs")
}

#[test]
fn v8_create_element_ns_keeps_the_name() {
    let shown = eval(
        "<body></body>",
        "const show = el => [el.namespaceURI, el.prefix, el.localName, el.tagName, el.nodeName,
            kind(el)].map(String).join();
        return [
            show(create('urn:x', 'p:Name')), show(create(null, 'div')), show(create('', 'DIV')),
            show(create(HTML, 'h:div')), show(create(HTML, 'DIV')), show(create(SVG, 'animate')),
            show(document.createElement('svg')), show(create('urn:x', 'p:Name').cloneNode()),
        ].join('|').replaceAll(HTML, 'HTML').replaceAll(SVG, 'SVG');",
    );
    let expected = [
        "urn:x,p,Name,p:Name,p:Name,Element",
        "null,null,div,div,div,Element",
        "null,null,DIV,DIV,DIV,Element",
        "HTML,h,div,H:DIV,H:DIV,HTMLDivElement",
        "HTML,null,DIV,DIV,DIV,HTMLUnknownElement",
        "SVG,null,animate,animate,animate,SVGElement",
        "HTML,null,svg,SVG,SVG,HTMLUnknownElement",
        "urn:x,p,Name,p:Name,p:Name,Element",
    ];
    assert_eq!(shown, expected.join("|"));
}

#[test]
fn v8_create_element_ns_checks_the_name() {
    let errors = eval(
        "<body></body>",
        "const XMLNS = 'http://www.w3.org/2000/xmlns/';
        const names = [['urn:x', ''], ['urn:x', '1a'], ['urn:x', 'a b'], ['urn:x', ':a'],
            ['urn:x', 'a:'], [null, 'a:b'], ['urn:x', 'xml:a'], ['urn:x', 'xmlns'],
            [XMLNS, 'a'], [XMLNS, 'xmlns:a'], ['urn:x', 'a=b'], ['urn:x', '_a.b-c']];
        return names.map(([ns, name]) => {
            try { create(ns, name); return 'ok'; } catch (e) { return e.name; }
        }).join();",
    );
    let invalid = ["InvalidCharacterError"; 5].join(",");
    let namespace = ["NamespaceError"; 4].join(",");
    assert_eq!(errors, format!("{invalid},{namespace},ok,ok,ok"));
}

#[test]
fn v8_names_of_other_namespaces_are_not_html() {
    let shown = eval(
        "<body><svg><a href='#s'></a><title>drawing</title><script>window.ran = 1</script></svg>\
         <a href='#h'></a></body>",
        "const link = document.querySelector('svg a');
        const other = create('urn:x', 'x:INPUT');
        document.body.append(other, create(HTML, 'X-Y'), create('urn:x', 'x-y'));
        const tags = name => document.getElementsByTagName(name).length;
        return [
            kind(link), link.matches(':link'), document.links.length, document.title === '',
            document.querySelectorAll('script').length,
            tags('a'), tags('INPUT'), tags('x:INPUT'), tags('x:input'), tags('x-y'),
            other.matches(':enabled'), other.matches(':defined'), 'value' in other,
            document.querySelectorAll('INPUT').length,
        ].join();",
    );
    assert_eq!(
        shown,
        "SVGElement,true,1,true,1,2,0,1,0,1,false,true,false,1"
    );
}

#[test]
fn v8_prefixes_of_elements_declare_namespaces() {
    let shown = eval(
        "<body></body>",
        "const outer = create('urn:o', 'o:outer'), inner = create(null, 'inner');
        outer.append(inner);
        const same = create('urn:o', 'o:outer'), other = create('urn:o', 'q:outer');
        same.append(create(null, 'inner'));
        other.append(create(null, 'inner'));
        return [
            inner.lookupNamespaceURI('o'), inner.lookupPrefix('urn:o'),
            inner.lookupNamespaceURI(null), outer.isEqualNode(same), outer.isEqualNode(other),
        ].map(String).join();",
    );
    assert_eq!(shown, "urn:o,o,null,true,false");
}

#[test]
fn v8_custom_elements_are_html_elements() {
    let shown = eval(
        "<body></body>",
        "customElements.define('x-y', class extends HTMLElement { get own() { return 1; } });
        return [create(HTML, 'x-y').own, create(SVG, 'x-y').own, create(null, 'x-y').own]
            .map(String).join();",
    );
    assert_eq!(shown, "1,undefined,undefined");
}

#[test]
fn v8_inner_html_of_svg_makes_svg() {
    let shown = eval(
        "<body></body>",
        "const svg = create(SVG, 'svg'), group = create(SVG, 'g');
        group.innerHTML = '<circle/><foreignObject><p>text</p></foreignObject>';
        svg.append(group);
        const names = [...svg.querySelectorAll('*')].map(el => el.namespaceURI === SVG);
        return names.join() + ' ' + svg.innerHTML;",
    );
    assert_eq!(
        shown,
        "true,true,true,false <g><circle></circle>\
         <foreignObject><p>text</p></foreignObject></g>"
    );
}
