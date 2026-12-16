use super::runtime_with_render_doc;
use crate::html::Parser;

#[test]
fn box_metrics_are_prototype_accessors_backed_by_layout() {
    let dom = Parser::new(
        "<html><body><div id='box' style='width:200.6px;height:50px'></div>\
         <x-late id='late'></x-late></body></html>",
    )
    .parse_document();
    let mut runtime = runtime_with_render_doc(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const el = document.getElementById('box');
                const accessor = (proto, name) => {
                    const d = Object.getOwnPropertyDescriptor(proto, name);
                    return !!d && typeof d.get === 'function' && d.enumerable && d.configurable;
                };
                const own = ['offsetWidth', 'clientHeight', 'scrollTop']
                    .filter(name => Object.prototype.hasOwnProperty.call(el, name));
                let brand = 'none';
                try { Object.getOwnPropertyDescriptor(Element.prototype, 'clientWidth').get.call({}); }
                catch (e) { brand = e.name; }
                el.scrollTop = 40;
                return [
                    accessor(HTMLElement.prototype, 'offsetWidth'),
                    accessor(Element.prototype, 'clientWidth'),
                    accessor(Element.prototype, 'scrollTop'),
                    own.length, brand,
                    el.offsetWidth, el.clientHeight, el.scrollTop,
                    document.getElementById('late').offsetHeight > 0,
                ].join('|');
            })()"#
        ),
        Ok("true|true|true|0|TypeError|201|50|0|true".to_string())
    );
}
