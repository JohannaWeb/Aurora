//! `HTMLImageElement` beyond `src` and the dimensions.

use super::{blank_dom, runtime_with_render_doc};
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;

const PIXEL: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

#[test]
fn v8_image_members_have_their_defaults_and_reflect() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://example.test/a/page");
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const img = document.createElement('img');
            const defaults = ['crossOrigin', 'useMap', 'isMap', 'currentSrc', 'referrerPolicy',
                'decoding', 'loading', 'fetchPriority', 'name', 'lowsrc', 'align', 'hspace',
                'vspace', 'longDesc', 'border', 'x', 'y'].map(name => {
                    const own = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, name);
                    return own && own.enumerable ? JSON.stringify(img[name]) : name + ' missing';
                }).join();
            const out = [defaults];
            img.crossOrigin = 'bogus'; img.decoding = 'ASYNC'; img.loading = 'lazy';
            img.fetchPriority = 'nope'; img.referrerPolicy = 'origin'; img.isMap = true;
            img.longDesc = 'text.html'; img.border = null; img.name = 'n'; img.useMap = '#m';
            out.push([img.crossOrigin, img.decoding, img.loading, img.fetchPriority,
                img.referrerPolicy, img.isMap, img.longDesc, img.border, img.name, img.useMap].join());
            out.push([' 12px', '-4', 'x', '2147483648', '+7'].map(v => {
                img.setAttribute('hspace', v);
                return img.hspace;
            }).join());
            img.vspace = 4294967295;
            out.push(img.getAttribute('vspace'), img.getAttribute('longdesc'),
                img.getAttribute('fetchpriority'));
            img.src = 'b.png';
            out.push(img.currentSrc);
            return out.join(' | ');
        })()"#
        ),
        Ok([
            r#"null,"",false,"","","auto","eager","auto","","","",0,0,"","",0,0"#,
            "anonymous,async,lazy,auto,origin,true,https://example.test/a/text.html,,n,#m",
            "12,0,0,0,7",
            "0",
            "text.html",
            "nope",
            "https://example.test/a/b.png",
        ]
        .join(" | "))
    );
}

#[test]
fn v8_image_decode_settles_with_the_load() {
    let dom = Parser::new(
        "<html><body style='margin:0'><div style='height:30px'></div>\
         <img id='placed' style='display:block;margin-left:20px;width:5px;height:5px'></body></html>",
    )
    .parse_document();
    let mut runtime = runtime_with_render_doc(dom);
    runtime
        .execute(&format!(
            r#"globalThis.out = [];
            const image = src => Object.assign(new Image(), {{ src }});
            const report = (name, promise) => promise.then(
                value => out.push(name + ':' + value),
                error => out.push(name + ':' + error.name + ':' + (error instanceof DOMException)));
            const good = image('{PIXEL}');
            report('good', good.decode());
            report('broken', image('data:image/png;base64,AAAA').decode());
            const changed = image('{PIXEL}');
            report('changed', changed.decode());
            changed.src = 'data:image/png;base64,AAAA';
            report('empty', new Image().decode());
            report('receiver', HTMLImageElement.prototype.decode.call(document.body));"#
        ))
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while runtime.has_pending_loads() && std::time::Instant::now() < deadline {
        runtime.tick(crate::clock::now());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    runtime.tick(crate::clock::now());
    assert_eq!(
        runtime.eval_to_string("out.sort().join()"),
        Ok(
            "broken:EncodingError:true,changed:EncodingError:true,empty:EncodingError:true,\
            good:undefined,receiver:TypeError:false"
                .into()
        )
    );
    // An image that has already loaded settles without another load.
    runtime
        .execute("out.length = 0; report('again', good.decode());")
        .unwrap();
    assert_eq!(
        runtime.eval_to_string(
            "out.join() + '|' + [document.getElementById('placed'), good].flatMap(i => [i.x, i.y])"
        ),
        Ok("again:undefined|20,30,0,0".into())
    );
}
