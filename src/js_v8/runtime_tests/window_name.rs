use super::{V8Runtime, blank_dom};
use crate::js_engine::JsRuntime;

#[test]
fn v8_window_name_is_a_string_accessor() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const own = Object.getOwnPropertyDescriptor(window, 'name');
            const out = [JSON.stringify(window.name), own.enumerable, own.configurable,
                typeof own.get, own.set.length];
            window.name = { toString: () => 'main' };
            out.push(window.name);
            window.name = null;
            out.push(typeof name, name);
            try { window.name = Symbol(); } catch (e) { out.push(e.name); }
            out.push(name);
            return out.join();
        })()"#
        ),
        Ok(r#""",true,true,function,1,main,string,null,TypeError,null"#.into())
    );
    // Scripts may still declare their own global of that name.
    runtime.execute("var name = 7;").unwrap();
    assert_eq!(runtime.eval_to_string("typeof name"), Ok("string".into()));
}

#[test]
fn v8_frame_names_follow_the_element_and_script() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const frame = document.createElement('iframe');
            frame.name = 'a';
            document.body.append(frame);
            const inner = frame.contentWindow;
            const out = [inner.name, window.name === ''];
            inner.name = 'b';
            out.push(frame.name, inner.name, window.b === inner, 'a' in window);
            frame.name = 'c';
            out.push(inner.name, window.c === inner);
            frame.srcdoc = '<p>next</p>';
            out.push(frame.contentWindow.name);
            frame.removeAttribute('name');
            out.push(JSON.stringify(frame.contentWindow.name));
            frame.contentWindow.name = 'd';
            const last = frame.contentWindow;
            frame.remove();
            out.push(JSON.stringify(last.name));
            last.name = 'e';
            out.push(JSON.stringify(last.name));
            return out.join();
        })()"#
        ),
        Ok(r#"a,true,a,b,true,false,c,true,c,"","","""#.into())
    );
}
