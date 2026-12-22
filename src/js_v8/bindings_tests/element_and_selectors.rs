use super::runtime;
use crate::js_engine::NavigationHost;

#[test]
fn element_attributes_are_generated_and_toggle_attribute_works() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const names = ['getAttribute', 'setAttribute', 'removeAttribute', 'hasAttribute',
            'toggleAttribute', 'hasAttributes', 'getAttributeNS', 'setAttributeNS',
            'removeAttributeNS', 'hasAttributeNS'];
        const el = document.createElement('div');
        const misplaced = names.filter(n => typeof Element.prototype[n] !== 'function'
            || Object.prototype.hasOwnProperty.call(el, n));
        const text = document.createTextNode('t');
        const onText = names.filter(n => n in text);

        el.setAttribute('a', 1);
        const basics = [el.getAttribute('a'), el.getAttribute('missing'), el.hasAttribute('a'),
            el.hasAttributes(), el.getAttributeNS(null, 'a'), el.hasAttributeNS('x', 'a')];
        el.removeAttribute('a');
        basics.push(el.hasAttributes());

        const toggles = [el.toggleAttribute('t'), el.getAttribute('t'), el.toggleAttribute('t'),
            el.hasAttribute('t'), el.toggleAttribute('t', false), el.hasAttribute('t'),
            el.toggleAttribute('t', true), el.toggleAttribute('t', true), el.getAttribute('t')];

        el.id = 'x';
        const ids = [el.id, el.getAttribute('id'), Object.getOwnPropertyDescriptor(Element.prototype, 'id').set !== undefined];

        const seen = [];
        class Watched extends HTMLElement {
            static get observedAttributes() { return ['flag']; }
            attributeChangedCallback(name, oldValue, newValue) { seen.push(name + ':' + oldValue + '>' + newValue); }
        }
        customElements.define('x-watched', Watched);
        const watched = document.createElement('x-watched');
        watched.toggleAttribute('flag');
        watched.setAttribute('flag', 'on');
        watched.removeAttribute('flag');

        let arity = '';
        try { el.setAttribute('only-one'); } catch (e) { arity = e instanceof TypeError; }
        return [misplaced.length, onText.join(';'), basics.join('|'), toggles.join('|'),
            ids.join('|'), seen.join(','), arity].join(' / ');
    })()"#
        ),
        Ok("0 /  / 1||true|true|1|false|false / true||false|false|false|false|true|true| / x|x|true / flag:null>,flag:>on,flag:on>null / true".into())
    );
}

#[test]
fn anchors_expose_url_members_resolved_against_the_document() {
    let mut runtime = runtime();
    runtime.set_document_url("https://www.youtube.com/watch?v=abc");
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const a = document.createElement('a');
        const none = [a.href, a.protocol, a.pathname, a.host, a.origin];
        a.setAttribute('href', '/results?search_query=x#top');
        const parts = [a.href, a.protocol, a.host, a.hostname, a.port, a.pathname, a.search,
            a.hash, a.origin, String(a), a.toString() === a.href];
        a.pathname = 'feed/trending';
        a.search = 'gl=US';
        a.hash = '';
        a.port = '8443';
        const written = [a.getAttribute('href'), a.host];
        a.href = 'mailto:someone@example.com';
        const opaque = [a.protocol, a.pathname, a.host];
        a.href = 'http://[bad';
        const broken = [a.href, a.pathname, a.protocol];
        const area = document.createElement('area');
        area.href = 'https://example.com:81/p';
        return [none.join('|'), parts.join('|'), written.join('|'), opaque.join('|'), broken.join('|'),
            area.port, Object.prototype.hasOwnProperty.call(a, 'href'),
            'pathname' in document.createElement('div')].join(' / ');
    })()"#
        ),
        Ok("|:||| / https://www.youtube.com/results?search_query=x#top|https:|www.youtube.com|www.youtube.com||/results|?search_query=x|#top|https://www.youtube.com|https://www.youtube.com/results?search_query=x#top|true / https://www.youtube.com:8443/feed/trending?gl=US|www.youtube.com:8443 / mailto:|someone@example.com| / http://[bad||: / 81 / false / false".into())
    );
}

#[test]
fn element_identity_is_on_the_prototype() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const div = document.createElement('div');
        const custom = document.createElement('x-thing');
        const host = document.createElement('div');
        host.innerHTML = '<svg><clipPath></clipPath></svg>';
        const svg = host.firstChild, clip = svg.firstChild;
        const own = ['tagName', 'localName', 'namespaceURI', 'prefix']
            .filter(n => Object.prototype.hasOwnProperty.call(div, n));
        const html = 'http://www.w3.org/1999/xhtml', svgNs = 'http://www.w3.org/2000/svg';
        return [own.length,
            div.tagName, div.localName, div.namespaceURI === html, div.prefix,
            custom.tagName, custom.localName,
            svg.tagName, svg.localName, svg.namespaceURI === svgNs, svg.nodeName,
            clip.localName, clip.tagName === clip.nodeName,
            document.body.tagName, 'tagName' in document.createTextNode('t')].join('|');
    })()"#
        ),
        Ok("0|DIV|div|true||X-THING|x-thing|svg|svg|true|svg|clipPath|true|BODY|false".into())
    );
}

#[test]
fn script_elements_reflect_their_attributes() {
    let mut runtime = runtime();
    runtime.set_document_url("https://example.com/dir/page");
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const s = document.createElement('script');
        const own = ['src', 'type', 'async', 'defer', 'crossOrigin']
            .filter(n => Object.prototype.hasOwnProperty.call(s, n));
        const out = [own.join(","), JSON.stringify(s.src), String(s.crossOrigin)];
        s.src = 'a.js';
        s.type = 'module';
        s.defer = true;
        out.push(s.getAttribute('src'), s.src, s.getAttribute('type'), s.hasAttribute('defer'));
        s.defer = false;
        s.setAttribute('crossorigin', 'bogus');
        out.push(s.hasAttribute('defer'), s.crossOrigin);
        s.crossOrigin = 'USE-CREDENTIALS';
        out.push(s.crossOrigin);
        s.crossOrigin = null;
        out.push(s.hasAttribute('crossorigin'));
        return out.join('|');
    })()"#
        ),
        Ok("|\"\"|null|a.js|https://example.com/dir/a.js|module|true|false|anonymous|use-credentials|false".to_string())
    );
}

#[test]
fn selector_queries_are_generated_and_spec_shaped() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const box = document.createElement('div');
        box.className = 'box';
        box.innerHTML = '<p class="a b">1</p><div><p class="b\u000Ba">2</p><span class="a">3</span></div>';
        document.body.appendChild(box);
        const own = ['querySelector', 'querySelectorAll', 'matches', 'closest',
            'getElementsByTagName', 'getElementsByClassName']
            .filter(n => Object.prototype.hasOwnProperty.call(box, n)
                || Object.prototype.hasOwnProperty.call(document, n));
        const span = box.querySelector('span');
        const out = [own.length,
            box.querySelector('p').textContent, box.querySelectorAll('p').length,
            document.querySelector('.box') === box, document.querySelectorAll('.box p').length,
            span.matches('.a'), span.webkitMatchesSelector('div > span'), span.closest('.box') === box,
            span.closest('section'), box.getElementsByTagName('div').length,
            box.getElementsByTagName('*').length, box.getElementsByClassName('a b').length,
            box.getElementsByClassName(' ').length, document.getElementsByTagName('P').length >= 2,
            box.getElementsByClassName('b\u000Ba').length];
        for (const call of [() => box.querySelector('##'), () => span.matches(''),
                            () => span.closest('['), () => document.querySelectorAll('a,,b')]) {
            try { call(); out.push('no throw'); } catch (e) { out.push(e.name); }
        }
        const host = document.createElement('div');
        document.body.appendChild(host);
        const root = host.attachShadow({ mode: 'open' });
        root.innerHTML = '<i class="inside"></i>';
        out.push(root.querySelector('.inside') !== null, document.querySelector('.inside'));
        return out.join('|');
    })()"#
        ),
        Ok("0|1|2|true|2|true|true|true||1|4|1|0|true|1|SyntaxError|SyntaxError|SyntaxError|SyntaxError|true|".into())
    );
}
