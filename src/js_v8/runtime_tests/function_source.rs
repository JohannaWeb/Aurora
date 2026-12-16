use super::blank_dom;
use crate::js_v8::V8Runtime;

#[test]
fn engine_functions_report_native_source_and_page_functions_keep_theirs() {
    let mut runtime = V8Runtime::new(blank_dom());
    let result = runtime.eval_to_string(
        r#"
        const show = f => Function.prototype.toString.call(f);
        let constructed = 'no';
        try { new Function.prototype.toString(); } catch (e) { constructed = e.name; }
        [
            show(fetch),
            String(XMLHttpRequest),
            show(Function.prototype.toString),
            Function.prototype.toString.length,
            constructed,
            show(function page(a) { return a; }),
            show(Math.max),
        ].join('|')
        "#,
    );
    assert_eq!(
        result,
        Ok([
            "function fetch() { [native code] }",
            "function XMLHttpRequest() { [native code] }",
            "function toString() { [native code] }",
            "0",
            "TypeError",
            "function page(a) { return a; }",
            "function max() { [native code] }",
        ]
        .join("|"))
    );
    let err = runtime
        .eval_to_string("Function.prototype.toString.call({})")
        .unwrap_err();
    assert!(err.contains("TypeError"), "{err}");
}
