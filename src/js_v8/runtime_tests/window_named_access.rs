use super::*;

const PAGE: &str = "<html><body><p id=one></p><p id=two></p><div id=two></div><p name=para></p>\
    <a name=anchor></a><img name=image><form name=form1></form><embed name=embed1>\
    <object name=object1></object><input name=input1><img id=both name=both>\
    <svg id=drawing><g id=group></g></svg><p id=toString></p><p id=location></p><p id=name></p>\
    <p id='with space'></p><p id=7></p><template id=tpl><p id=inside></p></template>\
    <div id=host></div></body></html>";

/// Evaluates each expression in a page with [`PAGE`]; the answers are Chrome's.
fn check(cases: &[(&str, &str)]) {
    let mut rt = V8Runtime::new(Parser::new(PAGE).parse_document());
    for (expression, expected) in cases {
        let answer = rt.eval_to_string(&format!(
            "try {{ String({expression}) }} catch (e) {{ e.name }}"
        ));
        assert_eq!(answer.as_deref(), Ok(*expected), "{expression}");
    }
}

#[test]
fn elements_are_found_by_id_and_some_by_name() {
    check(&[
        ("one", "[object HTMLParagraphElement]"),
        ("one === document.getElementById('one')", "true"),
        (
            "[two.length, two[0].localName, two[1].localName]",
            "2,p,div",
        ),
        (
            "['para', 'anchor', 'image', 'form1', 'embed1', 'object1', 'input1', 'both', 'drawing',
              'group', 'with space', '7', 'tpl', 'inside', 'nothing', ''].map(name =>
                  window[name] === undefined ? '-' : window[name].localName)",
            "-,-,img,form,embed,object,-,img,svg,g,p,p,template,-,-,-",
        ),
        ("missing", "ReferenceError"),
        ("typeof missing", "undefined"),
    ]);
}

#[test]
fn a_name_never_hides_a_property() {
    check(&[
        ("[typeof window.toString, typeof name, location === document.location]", "function,string,true"),
        ("['one' in window, window.hasOwnProperty('one'), Object.keys(window).includes('one')]", "true,false,false"),
        (
            "(() => { const holder = Object.getPrototypeOf(Window.prototype);
                 const { writable, enumerable, configurable } = Object.getOwnPropertyDescriptor(holder, 'one');
                 return [holder.hasOwnProperty('one'), Object.keys(holder).length, writable, enumerable, configurable] })()",
            "true,0,true,false,true",
        ),
        ("[window.one = 5, one, window.hasOwnProperty('one'), delete window.one, one]", "5,5,true,true,[object HTMLParagraphElement]"),
        ("(0, eval)('var group; typeof group')", "undefined"),
        ("Object.getPrototypeOf(Window.prototype).other = 1", "TypeError"),
        ("Object.defineProperty(Object.getPrototypeOf(Window.prototype), 'one', { value: 1 })", "TypeError"),
        ("window.other = 1", "1"),
    ]);
}

#[test]
fn named_access_follows_the_document() {
    check(&[
        (
            "(() => { const element = document.createElement('p'), seen = [];
                 const look = () => seen.push(typeof window.before, typeof window.after);
                 element.id = 'before'; look();
                 document.body.append(element); look();
                 element.id = 'after'; look();
                 element.remove(); look();
                 return seen })()",
            "undefined,undefined,object,undefined,undefined,object,undefined,undefined",
        ),
        (
            "(() => { host.attachShadow({ mode: 'open' }).innerHTML = '<p id=shadowed></p>';
                 return typeof window.shadowed })()",
            "undefined",
        ),
    ]);
}
