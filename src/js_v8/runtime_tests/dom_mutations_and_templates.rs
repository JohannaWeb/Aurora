use super::blank_dom;
use crate::html::Parser;
use crate::js_engine::JsRuntime;
use crate::js_v8::V8Runtime;

#[test]
fn v8_append_child_moves_node_out_of_previous_parent() {
    // Regression: inserting a node that already has a parent must *move* it
    // (detach from the old parent first). Without this, the node stays parented
    // in two places, so `oldParent.firstChild` never changes — which spun
    // YouTube's `while (el.firstChild) frag.appendChild(el.firstChild)` icon
    // clear-loop forever.
    let dom = Parser::new(
        "<html><body><div id='a'><span id='c'></span></div><div id='b'></div></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const a = document.getElementById('a');
            const b = document.getElementById('b');
            const c = document.getElementById('c');
            b.appendChild(c);
            return [
                a.firstChild === null,        // c left a
                a.childNodes.length,          // a is now empty
                b.firstChild === c,           // c is now in b
                c.parentNode === b
            ].join('|');
            })()
            "#
        ),
        Ok("true|0|true|true".to_string())
    );

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const host = document.getElementById('a');
            const frag = document.createDocumentFragment();
            const one = document.createElement('span');
            const two = document.createElement('em');
            frag.appendChild(one);
            frag.appendChild(two);
            host.appendChild(frag);
            return [
                frag.childNodes.length,
                host.childNodes.length,
                host.firstChild === one,
                host.lastChild === two,
                one.parentNode === host,
                two.parentNode === host
            ].join('|');
            })()
            "#
        ),
        Ok("0|2|true|true|true|true".to_string())
    );

    // A clear-and-rebuild loop must terminate.
    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const b = document.getElementById('b');
            const frag = document.createDocumentFragment();
            let guard = 0;
            while (b.firstChild) {
                frag.appendChild(b.firstChild);
                if (++guard > 1000) return 'runaway';
            }
            return frag.childNodes.length + '|' + (b.firstChild === null);
            })()
            "#
        ),
        Ok("1|true".to_string())
    );
}

#[test]
fn v8_supports_prepend_before_after_mutation_helpers() {
    let dom =
        Parser::new("<html><body><div id='root'><span id='middle'></span></div></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            const root = document.getElementById('root');
            const middle = document.getElementById('middle');
            root.prepend('lead');
            middle.before(document.createElement('before'));
            middle.after(document.createElement('after'), 'tail');
            Array.prototype.map.call(root.childNodes, n => n.nodeType === 1 ? n.localName : n.textContent).join('|')
            "#
        ),
        Ok("lead|before|span|after|tail".to_string())
    );
}

#[test]
fn v8_supports_insert_adjacent_and_replace_helpers() {
    let dom =
        Parser::new("<html><body><div id='root'><span id='middle'></span></div></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const root = document.getElementById('root');
            const middle = document.getElementById('middle');
            middle.insertAdjacentHTML('beforebegin', '<b id="before">B</b>');
            middle.insertAdjacentText('afterend', 'tail');
            const after = document.createElement('i');
            after.id = 'after';
            middle.insertAdjacentElement('afterend', after);
            return Array.prototype.map.call(root.childNodes, n => n.nodeType === 1 ? n.localName + ':' + (n.id || '') : n.textContent).join('|');
            })()
            "#
        ),
        Ok("b:before|span:middle|i:after|tail".to_string())
    );

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const root = document.getElementById('root');
            root.replaceChildren('start', document.createElement('main'));
            return root.firstChild.textContent + '|' + root.lastElementChild.localName + '|' + root.childElementCount;
            })()
            "#
        ),
        Ok("start|main|1".to_string())
    );

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const main = document.querySelector('main');
            main.replaceWith(document.createElement('aside'), 'end');
            return Array.prototype.map.call(document.getElementById('root').childNodes, n => n.nodeType === 1 ? n.localName : n.textContent).join('|');
            })()
            "#
        ),
        Ok("start|aside|end".to_string())
    );
}

#[test]
fn v8_template_inner_html_parses_as_fragment() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const template = document.createElement('template');
            template.innerHTML = '<!--scope--><yt-guide-manager id="guide-service"></yt-guide-manager><div id="x">y</div>';
            const first = template.content.firstChild;
            return [
                template.content.childNodes.length,
                first.nodeType,
                first.localName || first.nodeName,
                first.nextSibling ? first.nextSibling.localName : 'none',
                template.innerHTML.indexOf('<html') === -1
            ].join('|');
            })()
            "#
        ),
        Ok("3|8|#comment|yt-guide-manager|true".to_string())
    );
}

#[test]
fn v8_markup_is_parsed_as_the_contents_of_its_element() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime
        .execute(
            r#"
            var parsed = (tag, html) => {
                const el = document.createElement(tag);
                el.innerHTML = html;
                return el.innerHTML;
            };
            var adjacent = (outer, position, html) => {
                const el = document.createElement('div');
                el.innerHTML = outer;
                el.firstChild.insertAdjacentHTML(position, html);
                for (const node of el.querySelectorAll('*'))
                    if (!node.parentNode.contains(node)) return 'no parent';
                return el.innerHTML;
            };
            "#,
        )
        .unwrap();
    for (script, expected) in [
        // What a document has in its head
        (
            "parsed('div', '<!--c--><style>a{}</style><title>t</title><p></p>')",
            "<!--c--><style>a{}</style><title>t</title><p></p>",
        ),
        (
            "parsed('div', '<template><b></b></template><i></i>')",
            "<template><b></b></template><i></i>",
        ),
        // Text needs no escaped quotes, attributes do
        (
            "parsed('p', '<a title=\"&quot;\">\"&amp;&nbsp;</a>')",
            "<a title=\"&quot;\">\"&amp;&nbsp;</a>",
        ),
        // What only a table can contain
        ("parsed('tr', '<td>1</td>')", "<td>1</td>"),
        ("parsed('div', '<td>1</td>')", "1"),
        ("parsed('template', '<tr></tr>')", "<tr></tr>"),
        ("parsed('textarea', '<b>')", "&lt;b&gt;"),
        (
            "parsed('html', '<p></p>')",
            "<head></head><body><p></p></body>",
        ),
        (
            "adjacent('<p></p>', 'beforebegin', '<style></style>')",
            "<style></style><p></p>",
        ),
        (
            "adjacent('<p></p>', 'afterend', '<ul><li><b></b></li></ul>')",
            "<p></p><ul><li><b></b></li></ul>",
        ),
        (
            "adjacent('<form></form>', 'beforeend', '<form><b></b></form>')",
            "<form><b></b></form>",
        ),
    ] {
        assert_eq!(
            runtime.eval_to_string(script),
            Ok(expected.into()),
            "{script}"
        );
    }
}

#[test]
fn v8_template_content_children_keep_parent_links() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const template = document.createElement('template');
            template.innerHTML = '<div id="a"><span id="b"></span></div><p id="c"></p>';
            const original = template.content;
            const cloned = original.cloneNode(true);
            const firstOriginal = original.firstChild;
            const firstClone = cloned.firstChild;
            return [
                firstOriginal.parentNode === original,
                firstOriginal.firstChild.parentNode === firstOriginal,
                firstClone.parentNode === cloned,
                firstClone.firstChild.parentNode === firstClone
            ].join('|');
            })()
            "#
        ),
        Ok("true|true|true|true".to_string())
    );
}

#[test]
fn v8_template_content_parent_and_siblings_are_visible() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const template = document.createElement('template');
            template.innerHTML = '<div id="a"></div><p id="b"></p>';
            const content = template.content;
            const first = content.firstChild;
            const second = first.nextSibling;
            return [
                first.parentNode === content,
                second.parentNode === content,
                first.nextSibling === second,
                second.previousSibling === first
            ].join('|');
            })()
            "#
        ),
        Ok("true|true|true|true".to_string())
    );
}

#[test]
fn v8_dom_constructor_prototypes_forward_to_native_wrappers() {
    let dom =
        Parser::new("<html><body><div id='root'><span id='child'></span></div></body></html>")
            .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const root = document.getElementById('root');
            const child = HTMLElement.prototype.querySelector.call(root, '#child');
            HTMLElement.prototype.setAttribute.call(child, 'data-proto', 'ok');
            const clone = Node.prototype.cloneNode.call(child, false);
            const rootNode = child.getRootNode();
            const all = DocumentFragment.prototype.querySelectorAll.call(document.createRange().createContextualFragment('<a></a><b></b>'), 'a,b');
            return [child.id, child.getAttribute('data-proto'), clone.localName, rootNode.nodeType, Node.prototype.contains.call(root, child), all.length, '__shady_appendChild' in {}].join('|');
            })()
            "#
        ),
        // The connected span's root is the document (nodeType 9).
        Ok("child|ok|span|9|true|2|false".to_string())
    );
}
