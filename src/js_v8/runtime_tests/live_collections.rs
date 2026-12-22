use super::*;
use crate::js_engine::JsRuntime;

const PAGE: &str = "<html><body><div id=r><p id=a class='k one' name=pa></p>text<p id=b class=k></p><!--c-->\
    <a id=c name=an href=/x>x</a><a name=nohref></a><img name=im><form id=f name=fo></form>\
    <span id=length></span><span id=item></span></div></body></html>";

/// Evaluates each expression in a page with [`PAGE`]; the answers are Chrome's.
fn check(cases: &[(&str, &str)]) {
    let mut rt = V8Runtime::new(Parser::new(PAGE).parse_document());
    rt.execute(
        "const r = document.getElementById('r'), C = r.children, N = r.childNodes;
         const kind = v => Object.prototype.toString.call(v).slice(8, -1);
         const flags = (o, k) => { const d = Object.getOwnPropertyDescriptor(o, k);
             return d && [d.writable, d.enumerable, d.configurable].join() };",
    )
    .unwrap();
    for (expression, expected) in cases {
        let answer = rt.eval_to_string(&format!(
            "try {{ String({expression}) }} catch (e) {{ String(e) }}"
        ));
        assert_eq!(answer.as_deref(), Ok(*expected), "{expression}");
    }
}

#[test]
fn the_interfaces_look_like_chromes() {
    check(&[
        (
            "[NodeList.length, Object.getOwnPropertyNames(NodeList.prototype).sort()]",
            "0,constructor,entries,forEach,item,keys,length,values",
        ),
        (
            "Object.getOwnPropertyNames(HTMLCollection.prototype).sort()",
            "constructor,item,length,namedItem",
        ),
        (
            "new NodeList",
            "TypeError: Failed to construct 'NodeList': Illegal constructor",
        ),
        ("HTMLCollection()", "TypeError: Illegal constructor"),
        ("NodeList.prototype.length", "TypeError: Illegal invocation"),
        (
            "HTMLCollection.prototype.item.call([], 0)",
            "TypeError: Illegal invocation",
        ),
        (
            "N.item()",
            "TypeError: Failed to execute 'item' on 'NodeList': 1 argument required, but only 0 present.",
        ),
        (
            "C.namedItem()",
            "TypeError: Failed to execute 'namedItem' on 'HTMLCollection': 1 argument required, but only 0 present.",
        ),
        (
            "['entries', 'forEach', 'keys', 'values'].every(m => NodeList.prototype[m] === Array.prototype[m])",
            "true",
        ),
        (
            "[NodeList, HTMLCollection].every(i => i.prototype[Symbol.iterator] === Array.prototype.values)",
            "true",
        ),
        (
            "[kind(N), kind(C), N instanceof NodeList, C instanceof HTMLCollection, Array.isArray(C)]",
            "NodeList,HTMLCollection,true,true,false",
        ),
    ]);
}

#[test]
fn every_kind_shows_its_nodes_and_keeps_its_object() {
    let show = |list: &str| {
        format!(
            "[kind({list}), {list}.length, {list} === {list}, {list}[0]?.localName, {list}[99], {list}.item(99), [...{list}].length]"
        )
    };
    let cases = [
        ("N", "NodeList,10,true,p,,,10"),
        ("C", "HTMLCollection,8,true,p,,,8"),
        ("r.querySelectorAll('p')", "NodeList,2,false,p,,,2"),
        ("r.querySelectorAll('none')", "NodeList,0,false,,,,0"),
        ("r.getElementsByTagName('p')", "HTMLCollection,2,true,p,,,2"),
        ("r.getElementsByTagName('*')", "HTMLCollection,8,true,p,,,8"),
        (
            "r.getElementsByClassName('k')",
            "HTMLCollection,2,true,p,,,2",
        ),
        ("document.getElementsByName('an')", "NodeList,1,true,a,,,1"),
        ("document.images", "HTMLCollection,1,true,img,,,1"),
        ("document.forms", "HTMLCollection,1,true,form,,,1"),
        ("document.links", "HTMLCollection,1,true,a,,,1"),
        ("document.anchors", "HTMLCollection,2,true,a,,,2"),
        ("document.applets", "HTMLCollection,0,true,,,,0"),
        ("document.scripts", "HTMLCollection,0,true,,,,0"),
        ("document.children", "HTMLCollection,1,true,html,,,1"),
        ("N[1].childNodes", "NodeList,0,true,,,,0"),
    ];
    for (list, expected) in cases {
        check(&[(&show(list), expected)]);
    }
    check(&[("document.plugins === document.embeds", "true")]);
}

#[test]
fn elements_are_found_by_name() {
    check(&[
        (
            "Object.getOwnPropertyNames(C)",
            "0,1,2,3,4,5,6,7,a,pa,b,c,an,nohref,im,f,fo,length,item",
        ),
        ("Object.keys(C)", "0,1,2,3,4,5,6,7"),
        (
            "(() => { const keys = []; for (const k in C) keys.push(k); return keys })()",
            "0,1,2,3,4,5,6,7,length,item,namedItem",
        ),
        (
            "[C.a === r.firstChild, C.pa === r.firstChild, C.an.localName, C.im.localName, C.zz]",
            "true,true,a,img,",
        ),
        // A name hides neither the length nor a method.
        (
            "[C.length, typeof C.item, C.namedItem('length').localName]",
            "8,function,span",
        ),
        (
            "[C.namedItem(''), C.namedItem('zz'), C.namedItem('pa') === C[0]]",
            ",,true",
        ),
        (
            "['a' in C, 'zz' in C, 0 in C, 99 in C, C.hasOwnProperty('a')]",
            "true,false,true,false,true",
        ),
        (
            "[flags(C, 0), flags(C, 'a'), flags(N, 0), flags(C, 99)].join('|')",
            "false,true,true|false,false,true|false,true,true|",
        ),
        (
            "[C.item('1').id, C.item('x').id, C.item(1.9).id, C.item(4294967296).id, C.item(-1)]",
            "b,a,b,a,",
        ),
    ]);
}

#[test]
fn script_cannot_change_a_collection() {
    let set = "TypeError: Failed to set";
    let on = "on 'HTMLCollection'";
    check(&[
        (
            "(C[0] = 1, C[99] = 1, C.a = 1, [C[0] === 1, C[99], C.a === 1])",
            "false,,false",
        ),
        (
            "Object.defineProperty(C, 0, { value: 1 })",
            &format!("{set} an indexed property [0] {on}: Index property setter is not supported."),
        ),
        (
            "Object.defineProperty(C, 'a', { value: 1 })",
            &format!("{set} a named property 'a' {on}: Named property setter is not supported."),
        ),
        (
            "[delete C[0], delete C[99], delete C.a]",
            "false,true,false",
        ),
        ("[C.foo = 1, C.foo, delete C.foo, C.foo]", "1,1,true,"),
    ]);
}

#[test]
fn collections_follow_the_document() {
    check(&[(
        "(() => { const tag = r.getElementsByTagName('p'), named = document.getElementsByName('new'),
                 cls = r.getElementsByClassName('k'), fixed = r.querySelectorAll('p'), seen = [];
             const look = () => seen.push([C.length, N.length, tag.length, cls.length, named.length, fixed.length].join('/'));
             look();
             const e = document.createElement('p'); r.append(e); look();
             e.className = 'k'; look();
             e.setAttribute('name', 'new'); look();
             e.id = 'fresh'; seen.push(C.fresh === e);
             e.remove(); look();
             r.firstChild.className = ''; look();
             r.innerHTML = '<p>'; look();
             r.textContent = 'x'; look();
             r.replaceChildren(e, 'y'); look();
             r.insertBefore(document.createElement('i'), e); look();
             seen.push(C[0].localName, C[1] === e, fixed[0].id);
             return seen })()",
        "8/10/2/2/0/2,9/11/3/2/0/2,9/11/3/3/0/2,9/11/3/3/1/2,true,8/10/2/2/0/2,8/10/2/1/0/2,\
         1/1/1/0/0/2,0/1/0/0/0/2,1/2/1/1/1/2,2/3/1/1/1/2,i,true,a",
    )]);
}

#[test]
fn array_functions_accept_a_collection() {
    check(&[
        ("[].concat(C).length", "1"),
        ("Array.prototype.slice.call(C, 0, 2).map(e => e.id)", "a,b"),
        (
            "Array.from(C, e => e.localName)",
            "p,p,a,a,img,form,span,span",
        ),
        (
            "(() => { const seen = []; N.forEach(function (n, i, list) { seen.push(i, list === N, this === r) }, r); return seen.slice(0, 6) })()",
            "0,true,true,1,true,true",
        ),
        ("JSON.stringify(document.createElement('p').children)", "{}"),
        (
            "(document.body.insertAdjacentHTML('beforeend', '<i id=twin></i><b id=twin></b>'), [kind(twin), twin.length, twin === window.twin])",
            "HTMLCollection,2,true",
        ),
    ]);
}
