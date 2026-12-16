use super::super::{blank_dom, test_identity};
use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn image_loads_fire_load_and_error() {
    let dom = blank_dom();
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));
    runtime
        .execute(
            r#"
        var log = [];
        function add(name, src) {
            var img = document.createElement('img');
            img.addEventListener('load', function(e) { log.push(name + ' load ' + e.isTrusted + ' ' + img.naturalWidth + 'x' + img.naturalHeight); });
            img.addEventListener('error', function() { log.push(name + ' error ' + img.complete + ' ' + img.naturalWidth); });
            img.onload = function() { log.push(name + ' onload'); };
            document.body.appendChild(img);
            img.src = src;
            return img;
        }
        // A 3x2 PNG, a GIF that is not one, and one whose src is removed again.
        var png = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAADElEQVR4nGNgIA4AAABUAAG5uxhVAAAAAElFTkSuQmCC';
        var ok = add('ok', png);
        add('broken', 'data:image/gif;base64,AAAA');
        add('removed', 'data:image/gif;base64,AAAA').removeAttribute('src');
        log.push('set ' + ok.complete);
        var empty = document.createElement('img');
        log.push('empty ' + empty.complete);

        var detached = new Image(40);
        var events = [];
        detached.addEventListener('load', e => events.push(e.target === detached));
        detached.onload = () => events.push(detached.isConnected, detached.complete,
            detached.width, detached.height, detached.naturalWidth, detached.naturalHeight);
        detached.src = png;
    "#,
        )
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.has_pending_loads() && std::time::Instant::now() < deadline {
        runtime.tick(crate::clock::now());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        runtime.eval_to_string("log.slice().sort().join(' | ')"),
        Ok("broken error true 0 | empty true | ok load true 3x2 | ok onload | set false".into())
    );
    assert_eq!(
        runtime.eval_to_string("events.join()"),
        Ok("true,false,true,40,2,3,2".into())
    );
}

#[test]
fn rendered_image_dimensions_follow_the_content_box() {
    let dom = blank_dom();
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const img = new Image(40, 20);
                img.setAttribute('style', 'display:block;width:60px;height:30px;padding:5px;border:2px solid');
                document.body.appendChild(img);
                const out = [img.width, img.height];
                img.style.display = 'none';
                out.push(img.width, img.height);
                return out.join();
            })()"#
        ),
        Ok("60,30,40,20".into())
    );
}

#[test]
fn intersection_observer_follows_layout_and_scrolling() {
    let dom = Parser::new(
        "<html><body style='margin:0'><div id='top' style='height:100px'></div>\
         <div style='height:2000px'></div><div id='low' style='height:200px'></div>\
         <div id='gone' style='display:none'></div></body></html>",
    )
    .parse_document();
    crate::dom::reparent_subtree(&dom);
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));
    runtime
        .execute(
            r#"
        var log = [];
        var observer = new IntersectionObserver(function(entries, self) {
            entries.forEach(function(e) {
                log.push(e.target.id + ' ' + e.isIntersecting + ' ' + e.intersectionRatio + ' @' + e.boundingClientRect.top
                    + (self === observer ? '' : ' wrong observer'));
            });
        }, { threshold: [0, 0.5] });
        ['top', 'low', 'gone'].forEach(function(id) { observer.observe(document.getElementById(id)); });
        function takeLog() { return log.splice(0).join(', '); }
    "#,
        )
        .unwrap();
    let settle = |runtime: &mut V8Runtime, scroll_y: f64| {
        runtime.set_scroll_position(0.0, scroll_y);
        runtime.tick(crate::clock::now());
        runtime.drain_animation_frame_callbacks(crate::clock::now());
        runtime.eval_to_string("takeLog()").unwrap()
    };
    assert_eq!(
        settle(&mut runtime, 0.0),
        "top true 1 @0, low false 0 @2100, gone false 0 @0",
        "every target is reported once initially"
    );
    assert_eq!(settle(&mut runtime, 0.0), "");
    assert_eq!(
        settle(&mut runtime, 1650.0),
        "top false 0 @-1650, low true 0.75 @450"
    );
    assert_eq!(
        settle(&mut runtime, 1700.0),
        "",
        "0.75 and 1 are past the same thresholds"
    );
    runtime
        .execute("observer.unobserve(document.getElementById('low'))")
        .unwrap();
    assert_eq!(settle(&mut runtime, 0.0), "top true 1 @0");
    assert_eq!(
        runtime.eval_to_string(
            "['intersectionRatio' in IntersectionObserverEntry.prototype, observer.rootMargin, observer.thresholds.join()].join('|')"
        ),
        Ok("true|0px 0px 0px 0px|0,0.5".into())
    );
}

#[test]
fn resize_observer_reports_layout_changes_in_depth_order() {
    let dom = Parser::new(
        "<html><body style='margin:0'>\
         <div id='outer' style='width:200px;height:100px;padding:10px;border:5px solid'>\
         <div id='inner' style='width:50px;height:20px'></div></div>\
         <div id='empty' style='display:none'></div></body></html>",
    )
    .parse_document();
    crate::dom::reparent_subtree(&dom);
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));
    runtime
        .execute(
            r#"
        var log = [];
        var $ = function(id) { return document.getElementById(id); };
        function describe(e) {
            var r = e.contentRect, b = e.borderBoxSize[0];
            return e.target.id + ' ' + [r.x, r.y, r.width, r.height].join(',') + ' border ' + b.inlineSize + 'x' + b.blockSize;
        }
        var observer = new ResizeObserver(function(entries, self) {
            entries.forEach(function(e) { log.push(describe(e) + (self === observer ? '' : ' wrong observer')); });
        });
        observer.observe($('outer'));
        observer.observe($('empty'));
        var borders = new ResizeObserver(function(entries) {
            entries.forEach(function(e) { log.push('border-box ' + e.target.id); });
        });
        borders.observe($('inner'), { box: 'border-box' });
        window.addEventListener('error', function(e) { log.push('error ' + e.message); });
        function takeLog() { return log.splice(0).join(' | '); }
    "#,
        )
        .unwrap();
    let frame = |runtime: &mut V8Runtime, script: &str| {
        runtime.execute(script).unwrap();
        runtime.tick(crate::clock::now());
        runtime.eval_to_string("takeLog()").unwrap()
    };
    assert_eq!(
        frame(&mut runtime, ""),
        "outer 10,10,200,100 border 230x130 | border-box inner",
        "rendered, non-empty targets fire once on observe"
    );
    assert_eq!(frame(&mut runtime, ""), "", "nothing changed");
    assert_eq!(
        frame(&mut runtime, "$('outer').style.width = '300px'"),
        "outer 10,10,300,100 border 330x130"
    );
    assert_eq!(
        frame(&mut runtime, "$('outer').style.display = 'none'"),
        "outer 0,0,0,0 border 0x0 | border-box inner"
    );
    assert_eq!(
        frame(&mut runtime, "$('outer').style.display = 'block'"),
        "outer 10,10,300,100 border 330x130 | border-box inner"
    );

    // A callback that grows a deeper element is delivered in the same frame;
    // one that grows a shallower element waits for the next frame.
    let deeper = "var grow = new ResizeObserver(function(entries) { \
                      log.push('grow ' + entries[0].target.id); $('inner').style.height = '40px'; }); \
                  grow.observe($('outer'), { box: 'border-box' });";
    assert_eq!(frame(&mut runtime, deeper), "grow outer | border-box inner");
    runtime
        .execute("grow.disconnect(); borders.disconnect();")
        .unwrap();
    let shallower = "var shrink = new ResizeObserver(function(entries) { \
                         log.push('shrink ' + entries[0].target.id); $('outer').style.width = '100px'; }); \
                     shrink.observe($('inner'));";
    assert_eq!(
        frame(&mut runtime, shallower),
        "shrink inner | error ResizeObserver loop completed with undelivered notifications."
    );
    assert_eq!(
        frame(&mut runtime, ""),
        "outer 10,10,100,100 border 130x130"
    );

    runtime
        .execute("observer.disconnect(); shrink.disconnect()")
        .unwrap();
    assert_eq!(frame(&mut runtime, "$('outer').style.width = '50px'"), "");
    assert_eq!(
        runtime.eval_to_string(
            "(() => { try { new ResizeObserver(function() {}).observe($('outer'), { box: 'margin-box' }); return 'no throw'; } \
             catch (e) { return e.constructor.name; } })()"
        ),
        Ok("TypeError".into())
    );
}

#[test]
fn page_script_scrolls_the_viewport_and_sees_scroll_events() {
    let dom =
        Parser::new("<html><body style='margin:0'><div style='height:2600px'></div></body></html>")
            .parse_document();
    crate::dom::reparent_subtree(&dom);
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));
    runtime
        .execute(
            r#"
        var log = [];
        document.addEventListener('scroll', function(e) { log.push('document ' + e.bubbles + ' ' + scrollY); });
        window.addEventListener('scroll', function() { log.push('window ' + pageYOffset); });
        function takeLog() { return log.splice(0).join(', '); }
    "#,
        )
        .unwrap();
    let tick = |runtime: &mut V8Runtime| {
        runtime.tick(crate::clock::now());
        runtime.eval_to_string("takeLog()").unwrap()
    };

    runtime
        .execute("scrollTo(0, 500); scrollBy({top: 100}); scroll({left: 0})")
        .unwrap();
    assert_eq!(runtime.eval_to_string("String(scrollY)"), Ok("600".into()));
    assert_eq!(runtime.take_scroll_request(), Some((0.0, 600.0)));
    assert_eq!(runtime.take_scroll_request(), None);
    assert_eq!(
        tick(&mut runtime),
        "document true 600, window 600",
        "one event per frame"
    );
    assert_eq!(tick(&mut runtime), "");

    runtime.execute("scrollTo(0, 1e9)").unwrap();
    assert_eq!(
        runtime.eval_to_string("String(scrollY)"),
        Ok("2000".into()),
        "clamped to the page"
    );
    runtime.set_scroll_position(0.0, 0.0);
    assert_eq!(
        runtime.eval_to_string("String(scrollY)"),
        Ok("2000".into()),
        "script wins until taken"
    );
    assert_eq!(runtime.take_scroll_request(), Some((0.0, 2000.0)));
    tick(&mut runtime);

    runtime.set_scroll_position(0.0, 300.0);
    assert_eq!(
        tick(&mut runtime),
        "document true 300, window 300",
        "the window's scrolls fire too"
    );
    runtime.set_scroll_position(0.0, 300.0);
    assert_eq!(tick(&mut runtime), "");
}

#[test]
fn client_rects_and_hit_tests_are_viewport_relative() {
    let dom = Parser::new(
        "<html><body style='margin:0'><div id='bar' style='position:fixed;top:0;left:0;width:100px;height:40px'></div>\
         <div style='height:1000px'></div><div id='box' style='height:100px'></div>\
         <div style='height:1500px'></div></body></html>",
    )
    .parse_document();
    crate::dom::reparent_subtree(&dom);
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));
    let probe = r#"(() => {
        const top = (id) => document.getElementById(id).getBoundingClientRect().top;
        const hit = (x, y) => { const el = document.elementFromPoint(x, y); return el ? el.id || el.tagName : 'null'; };
        return [top('box'), top('bar'), hit(10, 10), hit(500, 1050 - scrollY), hit(10, -1), hit(10, 601),
            document.documentElement.scrollHeight, document.documentElement.clientHeight].join(' ');
    })()"#;
    assert_eq!(
        runtime.eval_to_string(probe),
        Ok("1000 0 bar null null null 2600 600".into()),
        "the box is below the viewport"
    );
    runtime.set_scroll_position(0.0, 700.0);
    assert_eq!(
        runtime.eval_to_string(probe),
        Ok("300 0 bar box null null 2600 600".into()),
        "scrolled boxes move up; the fixed bar stays at the top"
    );
}
