use super::{blank_dom, test_identity};
use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn v8_image_factory_creates_a_detached_dom_element() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://example.test/a/page");
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const img = new Image();
                const proto = Object.getOwnPropertyDescriptor(Image, 'prototype');
                const out = [img.localName, img.ownerDocument === document, img.isConnected,
                    img instanceof Image, img instanceof HTMLImageElement,
                    document.createElement('img') instanceof Image,
                    proto.value === HTMLImageElement.prototype, proto.writable, proto.configurable,
                    Image.name, Image.length, img.hasAttributes(), img.complete, img.width, img.height];
                img.src = 'pic.png';
                document.body.appendChild(img);
                out.push(img.src, img.getAttribute('src'), document.body.lastChild === img);
                try { Image(); } catch (e) { out.push(e.name); }
                return out.join();
            })()"#
        ),
        Ok(concat!(
            "img,true,false,true,true,true,true,false,false,Image,0,false,true,0,0,",
            "https://example.test/a/pic.png,pic.png,true,TypeError"
        ).into())
    );
}

#[test]
fn v8_image_dimensions_convert_and_reflect() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const img = new Image('40.9', 20);
                const out = [img.width, img.height, img.getAttribute('width'), img.getAttribute('height')];
                const second = new Image(undefined, 0);
                out.push(second.hasAttribute('width'), second.getAttribute('height'));
                img.width = 12.5;
                img.height = -1;
                out.push(img.getAttribute('width'), img.getAttribute('height'));
                img.setAttribute('width', ' +7px');
                img.removeAttribute('height');
                out.push(img.width, img.height);
                try { new Image(Symbol()); } catch (e) { out.push(e.name); }
                try { new Image(1, { valueOf() { throw new RangeError(); } }); }
                catch (e) { out.push(e.name); }
                return out.join();
            })()"#
        ),
        Ok("40,20,40,20,false,0,12,0,7,0,TypeError,RangeError".into())
    );
}

#[test]
fn v8_image_attributes_reflect() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://www.youtube.com/results");
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const img = document.createElement('img');
            const out = [img.src, img.alt, 'src' in HTMLImageElement.prototype, Object.hasOwn(img, 'src')];
            img.src = '//i.ytimg.com/vi/x/hq720.jpg';
            out.push(img.getAttribute('src'), img.src);
            img.setAttribute('src', 'logo.png');
            out.push(img.src);
            img.removeAttribute('src');
            out.push(img.src);
            img.srcset = 'a.png 1x'; img.sizes = '100vw'; img.alt = 'A';
            out.push(img.outerHTML);
            return out.join(' | ');
        })()"#
        ),
        Ok([
            "",
            "",
            "true",
            "false",
            "//i.ytimg.com/vi/x/hq720.jpg",
            "https://i.ytimg.com/vi/x/hq720.jpg",
            "https://www.youtube.com/logo.png",
            "",
            "<img alt=\"A\" sizes=\"100vw\" srcset=\"a.png 1x\">",
        ]
        .join(" | "))
    );
}

#[test]
fn v8_link_attributes_reflect() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://www.youtube.com/watch?v=1");
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
            const link = document.createElement('link');
            const out = [
                link.href,
                link.rel,
                link.crossOrigin === null,
                link.disabled,
                'href' in HTMLLinkElement.prototype,
                Object.hasOwn(link, 'href'),
                Object.hasOwn(link, 'type'),
            ];
            link.href = '/s/player/www-player.css';
            link.rel = 'stylesheet';
            link.as = 'style';
            link.media = 'screen';
            link.type = 'text/css';
            link.crossOrigin = 'use-credentials';
            link.integrity = 'sha256-abc';
            link.hreflang = 'en';
            link.referrerPolicy = 'no-referrer';
            link.disabled = true;
            out.push(
                link.getAttribute('href'),
                link.href,
                link.getAttribute('rel'),
                link.rel,
                link.as,
                link.media,
                link.type,
                link.crossOrigin,
                link.integrity,
                link.hreflang,
                link.referrerPolicy,
                link.disabled,
                link.hasAttribute('disabled')
            );
            link.crossOrigin = 'unknown-token';
            link.disabled = false;
            out.push(link.crossOrigin, link.hasAttribute('disabled'));
            link.crossOrigin = null;
            out.push(link.crossOrigin === null, link.hasAttribute('crossorigin'));
            return out.join('|');
        })()"#
        ),
        Ok([
            "",
            "",
            "true",
            "false",
            "true",
            "false",
            "false",
            "/s/player/www-player.css",
            "https://www.youtube.com/s/player/www-player.css",
            "stylesheet",
            "stylesheet",
            "style",
            "screen",
            "text/css",
            "use-credentials",
            "sha256-abc",
            "en",
            "no-referrer",
            "true",
            "true",
            "anonymous",
            "false",
            "true",
            "false",
        ]
        .join("|"))
    );
}

#[test]
fn v8_link_stylesheet_loads_and_fires_events() {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut request_line = String::new();
            let _ = reader.read_line(&mut request_line);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            if request_line.contains("/ok.css") {
                let css = "#target { width: 123px; }";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: text/css\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{css}",
                    css.len()
                );
            } else {
                let _ = write!(
                    stream,
                    "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                );
            }
        }
    });

    let base_url = format!("http://127.0.0.1:{port}/index.html");
    let dom = Parser::new("<html><head></head><body><div id='target'></div></body></html>")
        .parse_document();
    crate::dom::reparent_subtree(&dom);
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, Some(&base_url), &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom.clone(), Some(render_doc.clone()));
    runtime.set_document_url(&base_url);
    runtime
        .execute(
            r#"
            globalThis.__events = [];
            const ok = document.createElement('link');
            ok.id = 'ok-css';
            ok.addEventListener('load', e => __events.push('ok:load:' + e.isTrusted));
            ok.addEventListener('error', () => __events.push('ok:error'));
            ok.rel = 'stylesheet';
            ok.href = '/ok.css';
            document.head.appendChild(ok);

            const bad = document.createElement('link');
            bad.id = 'bad-css';
            bad.addEventListener('load', () => __events.push('bad:load'));
            bad.addEventListener('error', e => __events.push('bad:error:' + e.isTrusted));
            bad.rel = 'stylesheet';
            bad.href = '/missing.css';
            document.head.appendChild(bad);
            "#,
        )
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while (runtime.has_pending_loads() || render_doc.borrow().has_pending_resources())
        && std::time::Instant::now() < deadline
    {
        runtime.tick(crate::clock::now());
        if render_doc.borrow().has_delivered_resources() {
            render_doc.borrow_mut().perform_layout();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // Deliver any events whose fetches completed on the final iteration.
    runtime.tick(crate::clock::now());
    render_doc.borrow_mut().perform_layout();

    let mut events: Vec<String> = runtime
        .eval_to_string("__events.join(',')")
        .unwrap()
        .split(',')
        .map(String::from)
        .collect();
    events.sort();
    assert_eq!(events, vec!["bad:error:true", "ok:load:true"]);
    assert_eq!(
        runtime.eval_to_string("getComputedStyle(document.getElementById('target')).width"),
        Ok("123px".into())
    );
}
