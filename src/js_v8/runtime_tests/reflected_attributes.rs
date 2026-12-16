use super::blank_dom;
use crate::js_v8::V8Runtime;

#[test]
fn reflected_attributes_are_live_prototype_accessors() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const div = document.createElement('div');
                const input = document.createElement('input');
                const button = document.createElement('button');
                const iframe = document.createElement('iframe');
                input.setAttribute('name', 'q');
                input.setAttribute('type', 'SEARCH');
                button.type = 'bogus';
                iframe.src = '/frame';
                const own = [div, input, button, iframe]
                    .map(el => ['name', 'src', 'type', 'value', 'href']
                        .filter(n => Object.prototype.hasOwnProperty.call(el, n)).length)
                    .join('');
                return [
                    own, 'name' in div, div.src,
                    input.name, input.type, document.createElement('input').type,
                    button.type, button.getAttribute('type'),
                    iframe.getAttribute('src'), iframe.src.endsWith('/frame'),
                    typeof Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'name').get,
                ].join('|');
            })()"#
        ),
        Ok("0000|false||q|search|text|submit|bogus|/frame|true|function".to_string())
    );
}
