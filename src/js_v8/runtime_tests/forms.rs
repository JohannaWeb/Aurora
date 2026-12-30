//! Forms and what belongs to them.

use super::{V8Runtime, runtime_with_render_doc};
use crate::html::Parser;
use crate::js_engine::NavigationHost;

fn page(body: &str) -> V8Runtime {
    let html = format!("<!doctype html><html><body>{body}</body></html>");
    let mut runtime = runtime_with_render_doc(Parser::new(&html).parse_document());
    runtime.set_document_url("https://example.com/dir/page?old=1");
    let helpers = "globalThis.$ = (id) => document.getElementById(id); globalThis.seen = [];
        for (const type of ['submit', 'reset']) document.addEventListener(type, (e) => {
            seen.push(type + ':' + e.target.id + ':' + (e.submitter ? e.submitter.id : ''));
            if (globalThis.cancel) e.preventDefault(); }); ''";
    runtime.eval_to_string(helpers).unwrap();
    runtime
}

#[track_caller]
fn check(runtime: &mut V8Runtime, script: &str, expected: &str) {
    assert_eq!(runtime.eval_to_string(script).as_deref(), Ok(expected));
}

const FORM: &str = "<form id=f action=/search><input id=q name=q value=rust>\
    <input type=image id=i><input type=checkbox name=c id=c checked>\
    <fieldset disabled><input name=no value=1></fieldset>\
    <button id=b name=go value=1>Go</button><textarea id=t name=t>text</textarea></form>\
    <input id=out name=out form=f value=side><label id=l for=q>Q</label>";

#[test]
fn script_submits_a_form() {
    let mut runtime = page(FORM);
    check(&mut runtime, "$('f').submit(); seen.join()", "");
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://example.com/search?q=rust&c=on&t=text&out=side")
    );
    let script = "$('q').value = 'a b'; $('f').requestSubmit(); seen.join()";
    check(&mut runtime, script, "submit:f:");
    assert_eq!(
        runtime.take_pending_navigation().as_deref(),
        Some("https://example.com/search?q=a+b&c=on&t=text&out=side")
    );
    let script = "globalThis.cancel = true; $('f').requestSubmit($('b')); seen.pop()";
    check(&mut runtime, script, "submit:f:b");
    assert_eq!(runtime.take_pending_navigation(), None);
    check(
        &mut runtime,
        "['q', 'x'].map((id) => { const b = id === 'x' ? document.createElement('button') : $(id);
            try { $('f').requestSubmit(b); } catch (e) { return e.name; } }).join()",
        "TypeError,NotFoundError",
    );
}

#[test]
fn a_reset_brings_the_markup_back() {
    let mut runtime = page(FORM);
    let read = "[$('q').value, $('c').checked, $('t').value].join()";
    let change = "$('q').value = 'x'; $('c').checked = false; $('t').value = 'y';";
    check(&mut runtime, &format!("{change}{read}"), "x,false,y");
    let cancelled = format!("cancel = true; $('f').reset(); cancel = false; {read}");
    check(&mut runtime, &cancelled, "x,false,y");
    let reset = format!("$('f').reset(); {read}");
    check(&mut runtime, &reset, "rust,true,text");
    let button = format!("{change} $('b').type = 'reset'; $('b').click(); {read}");
    check(&mut runtime, &button, "rust,true,text");
    check(&mut runtime, "seen.join()", "reset:f:,reset:f:,reset:f:");
}

#[test]
fn a_form_knows_its_controls() {
    let mut runtime = page(FORM);
    for (script, expected) in [
        (
            "[...$('f').elements].map((e) => e.id || e.localName).join()",
            "q,c,fieldset,input,b,t,out",
        ),
        (
            "[$('f').length, $('f').elements.q === $('q'), $('out').form === $('f')].join()",
            "7,true,true",
        ),
        (
            "[$('l').control === $('q'), $('l').htmlFor, $('l').form === $('f')].join()",
            "true,q,true",
        ),
        (
            "[$('f').action, $('f').method, $('f').enctype].join()",
            "https://example.com/search,get,application/x-www-form-urlencoded",
        ),
        (
            "$('f').method = 'POST'; [$('f').method, $('f').getAttribute('method')].join()",
            "post,POST",
        ),
    ] {
        check(&mut runtime, script, expected);
    }
}

#[test]
fn controls_have_their_attributes_as_properties() {
    let mut runtime = page(FORM);
    for (script, expected) in [
        (
            "$('b').disabled = true; [$('b').disabled, $('b').outerHTML.includes('disabled'), \
          $('b').matches(':disabled')].join()",
            "true,true,true",
        ),
        (
            "$('b').disabled = false; [$('b').disabled, $('b').hasAttribute('disabled')].join()",
            "false,false",
        ),
        (
            "$('q').placeholder = 'Search'; $('q').readOnly = true; \
          [$('q').getAttribute('placeholder'), $('q').hasAttribute('readonly')].join()",
            "Search,true",
        ),
        (
            "[$('q').maxLength, $('q').size, $('t').rows, $('t').cols].join()",
            "-1,20,2,20",
        ),
        (
            "$('q').maxLength = 5; $('q').setAttribute('size', '0'); [$('q').maxLength, $('q').size].join()",
            "5,20",
        ),
        (
            "try { $('q').maxLength = -2; } catch (e) { e.name }",
            "IndexSizeError",
        ),
        ("$('t').rows = 0; $('t').getAttribute('rows')", "2"),
    ] {
        check(&mut runtime, script, expected);
    }
}
