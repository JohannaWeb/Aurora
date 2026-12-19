//! Inline scripts made with `createElement("script")` run during the
//! insertion that connects them.

use crate::html::Parser;
use crate::js_v8::V8Runtime;

fn runtime() -> V8Runtime {
    V8Runtime::new(Parser::new("<html><head></head><body></body></html>").parse_document())
}

#[test]
fn inline_inserted_script_runs_synchronously_once_as_current_script() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        window.log = [];
        const s = document.createElement('script');
        s.id = 'inl';
        s.textContent = "log.push('ran:' + document.currentScript.id)";
        log.push('before');
        document.body.appendChild(s);
        log.push('after:' + document.currentScript);
        document.head.appendChild(s);
        const detached = document.createElement('script');
        detached.textContent = "log.push('detached ran')";
        document.createElement('div').appendChild(detached);
        return log.join('|');
    })()"#
        ),
        Ok("before|ran:inl|after:null".to_string())
    );
}

#[test]
fn empty_inline_script_runs_when_it_gets_text_and_inner_html_never_runs() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        window.log = [];
        const s = document.createElement('script');
        document.body.appendChild(s);
        log.push('connected empty');
        s.appendChild(document.createTextNode("log.push('text ran')"));
        s.appendChild(document.createTextNode("log.push('again')"));
        const box = document.createElement('div');
        document.body.appendChild(box);
        box.innerHTML = "<script>log.push('innerHTML ran')<\/script>";
        const typed = document.createElement('script');
        typed.type = 'text/plain';
        typed.textContent = "log.push('plain ran')";
        document.body.appendChild(typed);
        return log.join('|');
    })()"#
        ),
        Ok("connected empty|text ran".to_string())
    );
}

#[test]
fn inline_script_errors_do_not_reach_the_inserting_call() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const s = document.createElement('script');
        s.textContent = "throw new Error('boom')";
        let caught = 'none';
        try { document.body.appendChild(s); } catch (e) { caught = e.message; }
        const t = document.createElement('script');
        t.textContent = 'window.afterThrow = 1';
        document.body.append(t);
        return caught + '|' + window.afterThrow;
    })()"#
        ),
        Ok("none|1".to_string())
    );
}
