use super::V8Runtime;
use crate::html::Parser;

fn eval(source: &str) -> String {
    let dom = Parser::new("<html><body><div id='d' class='one'></div><p id='p'></p></body></html>")
        .parse_document();
    V8Runtime::new(dom)
        .eval_to_string(source)
        .expect("the script runs")
}

#[test]
fn v8_attr_node_is_live_and_keeps_its_identity() {
    assert_eq!(
        eval(
            r#"(() => {
            const d = document.getElementById('d');
            const a = d.getAttributeNode('CLASS');
            const out = [a instanceof Attr, a instanceof Node, a.nodeType, a.nodeName, a.name, a.localName,
                a.namespaceURI, a.prefix, a.value, a.specified, a.ownerElement === d, a.parentNode,
                a.isConnected, a.ownerDocument === document, String(a)];
            out.push(a === d.getAttributeNode('class'), a === d.getAttributeNodeNS(null, 'class'));
            d.setAttribute('class', 'two');
            out.push(a.value, a.nodeValue, a.textContent);
            a.value = 'three';
            out.push(d.className);
            a.nodeValue = 'four';
            out.push(d.className);
            d.removeAttribute('class');
            out.push(a.value, a.ownerElement, d.getAttributeNode('class'));
            a.value = 'five';
            d.className = 'new';
            out.push(a.value, d.className, a === d.getAttributeNode('class'));
            return out.map(String).join();
        })()"#
        ),
        "true,true,2,class,class,class,null,null,one,true,true,null,false,true,[object Attr],\
         true,true,two,two,two,three,four,four,null,null,five,new,false"
    );
}

#[test]
fn v8_attribute_nodes_move_between_elements() {
    assert_eq!(
        eval(
            r#"(() => {
            const attempt = f => { try { return f(); } catch (e) { return e.name; } };
            const d = document.getElementById('d'), p = document.getElementById('p');
            const made = document.createAttribute('Data-X');
            made.value = '1';
            const out = [made.name, made.ownerElement, d.setAttributeNode(made), d.dataset.x,
                made.ownerElement === d, d.setAttributeNode(made) === made];
            out.push(attempt(() => p.setAttributeNode(made)), attempt(() => p.removeAttributeNode(made)));
            const other = document.createAttribute('data-x');
            other.value = '2';
            out.push(d.setAttributeNode(other) === made, made.value, made.ownerElement, d.dataset.x);
            out.push(d.removeAttributeNode(other) === other, other.value, d.hasAttribute('data-x'));
            p.setAttributeNode(other);
            out.push(p.dataset.x);
            const link = document.createAttributeNS('http://www.w3.org/1999/xlink', 'xlink:href');
            link.value = '#a';
            p.setAttributeNodeNS(link);
            out.push(link.prefix, link.localName, p.getAttributeNS(link.namespaceURI, 'href'));
            const copy = link.cloneNode();
            out.push(copy.name, copy.value, copy.ownerElement, copy.isEqualNode(link), copy === link);
            out.push(attempt(() => document.createAttribute('')), attempt(() => d.appendChild(copy)),
                attempt(() => d.setAttributeNode({})));
            return out.map(String).join();
        })()"#
        ),
        "data-x,null,null,1,true,true,InUseAttributeError,NotFoundError,true,1,null,2,true,2,false,2,\
         xlink,href,#a,xlink:href,#a,null,true,false,InvalidCharacterError,HierarchyRequestError,TypeError"
    );
}

#[test]
fn v8_attributes_map_and_names() {
    assert_eq!(
        eval(
            r#"(() => {
            const attempt = f => { try { return f(); } catch (e) { return e.name; } };
            const d = document.getElementById('d');
            const map = d.attributes, node = d.getAttributeNode('class');
            const same = map[1] === node && map.getNamedItem('class') === node;
            const removed = map.removeNamedItem('ID');
            const out = [same, map.item(0).name, map.item(5), removed.value, removed.ownerElement, d.id === '',
                map.getNamedItem('nope'), attempt(() => map.removeNamedItem('nope')),
                attempt(() => map.setNamedItem({ name: 'a' })), attempt(() => map.getNamedItem())];
            d.setAttributeNS('urn:x', 'x:y', 'v');
            out.push(d.attributes.getNamedItemNS('urn:x', 'y').value, d.getAttributeNames().join('/'));
            out.push(d.attributes.removeNamedItemNS('urn:x', 'y').name, d.getAttributeNames().length);
            out.push([...d.attributes].map(a => a.name + '=' + a.value).join('/'));
            return out.map(String).join();
        })()"#
        ),
        "true,class,null,d,null,true,null,NotFoundError,TypeError,TypeError,v,class/x:y,x:y,1,class=one"
    );
}

/// React empties an element this way before it fills it in again.
#[test]
fn v8_the_attributes_map_is_live() {
    assert_eq!(
        eval(
            r#"(() => {
            const d = document.getElementById('d'), map = d.attributes;
            const out = [map === d.attributes, map instanceof NamedNodeMap, String(map), map.length];
            d.setAttribute('title', 'new');
            out.push(map.length, map[2].name, map.title.value, map.title === map[2], map.item(2) === map[2],
                'title' in map, 'nope' in map, typeof map.length, Object.keys(map).join('/'));
            d.setAttribute('length', '9');
            out.push(map.length, map.getNamedItem('length').value);
            d.setAttributeNS(null, 'Upper', '');
            out.push(map.Upper, map.length);
            let rounds = 0;
            while (map.length && rounds < 9) { d.removeAttributeNode(map[0]); rounds++; }
            out.push(rounds, map.length, map[0], d.hasAttributes(), d.outerHTML.startsWith('<div>'));
            return out.map(String).join();
        })()"#
        ),
        "true,true,[object NamedNodeMap],2,3,title,new,true,true,true,false,number,0/1/2,4,9,\
         undefined,5,5,0,undefined,false,true"
    );
}

#[test]
fn v8_attributes_have_a_document_position() {
    assert_eq!(
        eval(
            r#"(() => {
            const d = document.getElementById('d'), p = document.getElementById('p');
            const id = d.getAttributeNode('id'), name = d.getAttributeNode('class');
            return [id.compareDocumentPosition(name), name.compareDocumentPosition(id),
                d.compareDocumentPosition(id), id.compareDocumentPosition(d),
                id.compareDocumentPosition(p), p.compareDocumentPosition(id),
                id.compareDocumentPosition(id), id.getRootNode() === id].map(String).join();
        })()"#
        ),
        "36,34,20,10,4,2,0,true"
    );
}
