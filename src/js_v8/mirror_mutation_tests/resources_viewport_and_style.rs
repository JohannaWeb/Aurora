use super::super::{blank_dom, test_identity};
use crate::blitz_document::BlitzDocument;
use crate::html::Parser;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn inserted_scripts_run_in_order_and_fire_load() {
    let dom = blank_dom();
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));
    runtime
        .execute(
            r#"
        var log = [];
        function js(code) { return 'data:text/javascript,' + encodeURIComponent(code); }
        function add(name, src, ordered) {
            var s = document.createElement('script');
            log.push(name + ' async ' + s.async);
            if (ordered) s.async = false;
            s.addEventListener('load', function(e) { log.push(name + ' load ' + e.isTrusted); });
            s.onerror = function() { log.push(name + ' error'); };
            if (src !== null) s.src = src;
            document.head.appendChild(s);
            return s;
        }
        add('one', js("log.push('one ran ' + (document.currentScript.id || '-'))"), true).id = 'first';
        add('two', js("log.push('two ran'); throw new Error('boom')"), true);
        add('bad', 'nope:', true);
        add('late', null, true).src = js("log.push('late ran')");
        var detached = document.createElement('script');
        detached.src = js("log.push('detached ran')");
        var box = document.createElement('div');
        box.innerHTML = '<script src="' + js("log.push('innerHTML ran')") + '"><\/script>';
        document.body.appendChild(box);
        log.push('inserted');
    "#,
        )
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.has_pending_loads() && std::time::Instant::now() < deadline {
        runtime.tick(crate::clock::now());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // Moving a script that ran does not run it again.
    runtime
        .execute("document.body.appendChild(document.getElementById('first'))")
        .unwrap();
    runtime.tick(crate::clock::now());
    assert_eq!(
        runtime.eval_to_string("log.join(' | ') + ' | ' + document.currentScript"),
        Ok(
            "one async true | two async true | bad async true | late async true | inserted \
            | one ran first | one load true | two ran | two load true | bad error \
            | late ran | late load true | null"
                .into()
        )
    );
}

#[test]
fn inserted_scripts_are_named_by_their_src_in_stacks() {
    let dom = blank_dom();
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));
    runtime.set_document_url("https://example.com/page");
    runtime
        .execute(
            r#"
        var src = 'data:text/javascript,' + encodeURIComponent("window.seen = new Error('x').stack");
        var s = document.createElement('script');
        s.src = src;
        document.head.appendChild(s);
    "#,
        )
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while runtime.has_pending_loads() && std::time::Instant::now() < deadline {
        runtime.tick(crate::clock::now());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        runtime.eval_to_string("window.seen.split('\\n')[1].indexOf('at ' + src + ':1:') >= 0"),
        Ok("true".into())
    );
}

#[test]
fn window_resize_updates_viewport_globals_events_and_match_media() {
    let dom = Parser::new(
        "<html><head><style>\
         #box { width: 100px; height: 20px; }\
         @media (min-width: 900px) { #box { width: 300px; } }\
         </style></head><body><div id='box'></div></body></html>",
    )
    .parse_document();
    crate::dom::reparent_subtree(&dom);
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc.clone()));
    runtime
        .execute(
            r#"
        var log = [];
        var wide = matchMedia('(min-width: 900px)');
        var portrait = matchMedia('(orientation: portrait)');
        var light = matchMedia('(prefers-color-scheme: light)');
        var multi = matchMedia('(max-width: 500px), (min-width: 900px) and (min-height: 700px)');
        var invalid = matchMedia('not all; { body {} }');
        log.push('init:' + innerWidth + 'x' + innerHeight + '/' + outerWidth + 'x' + outerHeight
            + '/screen:' + screen.width + 'x' + screen.height
            + '/vv:' + visualViewport.width + 'x' + visualViewport.height
            + '/wide:' + wide.matches + ':' + wide.media
            + '/portrait:' + portrait.matches
            + '/light:' + light.matches
            + '/multi:' + multi.matches
            + '/invalid:' + invalid.matches + ':' + invalid.media
            + '/box:' + document.getElementById('box').getBoundingClientRect().width);
        window.addEventListener('resize', function(e) {
            log.push('win:' + e.isTrusted + ':' + innerWidth + 'x' + innerHeight);
        });
        window.onresize = function() {
            log.push('onresize:' + innerWidth);
        };
        visualViewport.addEventListener('resize', function(e) {
            log.push('vv:' + e.isTrusted + ':' + visualViewport.width + 'x' + visualViewport.height);
        });
        visualViewport.onresize = function() {
            log.push('vvonresize:' + visualViewport.width);
        };
        wide.addEventListener('change', function(e) {
            log.push('wide-ev:' + (e instanceof MediaQueryListEvent) + ':' + e.isTrusted + ':' + e.matches + ':' + e.media);
        });
        wide.onchange = function(e) {
            log.push('wide-on:' + e.matches);
        };
        wide.addListener(function(e) {
            log.push('wide-legacy:' + e.matches);
        });
        portrait.addListener(function(e) {
            log.push('portrait:' + e.matches);
        });
    "#,
        )
        .unwrap();

    // Ticking without a resize must not fire resize or change events.
    runtime.tick(crate::clock::now());
    assert_eq!(
        runtime.eval_to_string("log.join(' | ')"),
        Ok(
            "init:800x600/800x600/screen:1920x1080/vv:800x600/wide:false:(min-width: 900px)\
            /portrait:false/light:true/multi:false/invalid:false:not all/box:100"
                .into()
        )
    );

    // Resize wider and taller: wide and multi flip true, portrait stays false, @media applies.
    render_doc.borrow_mut().set_viewport(1000, 750);
    runtime.tick(crate::clock::now());
    assert_eq!(
        runtime.eval_to_string("log.slice(1).join(' | ') + ' | box:' + document.getElementById('box').getBoundingClientRect().width + ' | multi:' + multi.matches"),
        Ok("win:true:1000x750 | onresize:1000 | vv:true:1000x750 | vvonresize:1000 \
            | wide-ev:true:true:true:(min-width: 900px) | wide-on:true | wide-legacy:true \
            | box:300 | multi:true"
            .into())
    );

    // Resize into portrait below 900px: wide flips false, portrait flips true.
    render_doc.borrow_mut().set_viewport(600, 900);
    runtime.tick(crate::clock::now());
    assert_eq!(
        runtime.eval_to_string("log.slice(8).join(' | ') + ' | box:' + document.getElementById('box').getBoundingClientRect().width"),
        Ok("win:true:600x900 | onresize:600 | vv:true:600x900 | vvonresize:600 \
            | wide-ev:true:true:false:(min-width: 900px) | wide-on:false | wide-legacy:false \
            | portrait:true | box:100"
            .into())
    );
}

#[test]
fn replacing_render_document_preserves_scroll_position_and_tracks_image_delivery() {
    let dom = Parser::new(
        "<html><body style='margin:0'><div style='height:1500px'></div>\
         <img id='pic' style='display:block;width:120px;height:80px'></body></html>",
    )
    .parse_document();
    crate::dom::reparent_subtree(&dom);
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom.clone(), Some(render_doc.clone()));
    runtime.execute("window.scrollTo(0, 700);").unwrap();
    runtime.tick(crate::clock::now());
    assert_eq!(
        runtime.eval_to_string(
            "Math.round(document.getElementById('pic').getBoundingClientRect().top)"
        ),
        Ok("800".into())
    );

    // Simulate a snapshot rebuild replacing the BlitzDocument at scroll_y = 0.
    let rebuilt = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    runtime.set_render_document(Some(rebuilt.clone()));
    assert_eq!(
        runtime.eval_to_string(
            "Math.round(document.getElementById('pic').getBoundingClientRect().top)"
        ),
        Ok("800".into()),
        "restoring scroll position keeps client rects and IntersectionObserver accurate across rebuilds"
    );

    // Assigning src triggers a Blitz fetch whose delivery flag clears on layout.
    runtime
        .execute("document.getElementById('pic').src = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAIAAAASFvFNAAAADElEQVR4nGNgIA4AAABUAAG5uxhVAAAAAElFTkSuQmCC';")
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while (rebuilt.borrow().has_pending_resources() || runtime.has_pending_loads())
        && std::time::Instant::now() < deadline
    {
        runtime.tick(crate::clock::now());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(rebuilt.borrow().has_delivered_resources());
    assert!(rebuilt.borrow_mut().perform_layout());
    assert!(!rebuilt.borrow().has_delivered_resources());
}

#[test]
fn get_computed_style_reads_stylo_values_layout_boxes_custom_props_and_pseudos() {
    let html = r#"<!DOCTYPE html>
<html>
<head>
<style>
  :root { --app-drawer-width: 240px; }
  body { margin: 0; color: #112233; direction: rtl; }
  .card {
    position: fixed;
    width: 50%;
    height: 80px;
    padding: 5px 10px;
    border: 2px solid #000000;
    margin-bottom: 12px;
    background-color: rgba(10, 20, 30, 0.5);
    float: right;
  }
  .card.border-box { box-sizing: border-box; width: 200px; }
  .card::before { content: "hi"; display: block; color: rgb(255, 0, 0); }
  .hidden { display: none; width: 50%; }
  .child { width: 50%; }
  .floated { float: right; }
</style>
</head>
<body>
  <div id="card" class="card">text</div>
  <div id="bbox" class="card border-box">bbox</div>
  <div id="floated" class="floated">floated</div>
  <div id="hidden" class="hidden"><div id="inside-hidden" class="child"></div></div>
  <span id="inline">inline</span>
</body>
</html>"#;
    let dom = Parser::new(html).parse_document();
    crate::dom::reparent_subtree(&dom);
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(
            &dom,
            Some("https://example.test/"),
            &test_identity(),
            800,
            600,
        )
        .unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const card = document.getElementById('card');
                const bbox = document.getElementById('bbox');
                const floated = document.getElementById('floated');
                const hidden = document.getElementById('hidden');
                const inside = document.getElementById('inside-hidden');
                const span = document.getElementById('inline');
                const cs = getComputedStyle(card);
                const before = getComputedStyle(card, '::before');
                const detached = document.createElement('div');
                detached.style.color = 'red';
                let readonlyErr = '';
                try { cs.setProperty('color', 'blue'); } catch (e) { readonlyErr = e.name; }
                let typeErr = '';
                try { getComputedStyle(document.createTextNode('x')); } catch (e) { typeErr = e.constructor.name; }
                return [
                    cs instanceof CSSStyleDeclaration,
                    cs.position,
                    cs.direction,
                    cs.color,
                    cs.backgroundColor,
                    cs.getPropertyValue('--app-drawer-width'),
                    cs.marginBottom,
                    cs.paddingLeft,
                    cs.padding,
                    cs.width,
                    getComputedStyle(bbox).width,
                    getComputedStyle(floated).cssFloat,
                    getComputedStyle(hidden).width,
                    getComputedStyle(inside).width,
                    getComputedStyle(span).width,
                    before.color,
                    before.display,
                    cs.length > 0 && cs[0] === cs.item(0),
                    getComputedStyle(detached).color,
                    readonlyErr,
                    typeErr,
                ].join('|');
            })()"#
        ),
        Ok(
            "true|fixed|rtl|rgb(17, 34, 51)|rgba(10, 20, 30, 0.5)|240px|12px|10px|5px 10px|400px|200px|right|50%|50%|auto|rgb(255, 0, 0)|block|true||NoModificationAllowedError|TypeError"
                .into()
        )
    );

    // Mutating inline style/class flushes Stylo/layout on demand.
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const card = document.getElementById('card');
                card.style.marginBottom = '33px';
                card.style.setProperty('position', 'sticky');
                const cs = getComputedStyle(card);
                return [cs.marginBottom, cs.position, cs.getPropertyValue('margin-bottom')].join('|');
            })()"#
        ),
        Ok("33px|sticky|33px".into())
    );
}

/// iron-fit-behavior centers YouTube's consent dialog with
/// `style.position = 'fixed'` plus `top`/`left`; those must reach layout,
/// not land as inert expandos on the style object.
#[test]
fn inline_style_exposes_every_stylo_property() {
    let html = r#"<!DOCTYPE html><html><body style="margin:0">
<div style="height:2000px"></div><div id="dlg" style="width:100px;height:50px"></div>
</body></html>"#;
    let dom = Parser::new(html).parse_document();
    crate::dom::reparent_subtree(&dom);
    let render_doc = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom, Some(render_doc));

    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const dlg = document.getElementById('dlg');
                const s = dlg.style;
                s.position = 'fixed';
                s.top = '20px';
                s.left = '30px';
                s.zIndex = 5;
                s.cssFloat = 'left';
                s['box-sizing'] = 'border-box';
                s.boxSizing = null;
                s.notACssProperty = 'kept';
                return [
                    s.position,
                    s.zIndex,
                    s.getPropertyValue('float'),
                    s.boxSizing === '',
                    'position' in s,
                    Object.keys(s).includes('notACssProperty'),
                    getComputedStyle(dlg).position,
                    dlg.getAttribute('style'),
                ].join('|');
            })()"#
        ),
        Ok("fixed|5|left|true|true|true|fixed|float: left; height: 50px; left: 30px; position: fixed; top: 20px; width: 100px; z-index: 5"
            .into())
    );
    // Layout picks the new box position up on the next frame.
    runtime.perform_style_and_layout();
    assert_eq!(
        runtime.eval_to_string(
            "(() => { const r = document.getElementById('dlg').getBoundingClientRect(); \
             return r.top + ',' + r.left; })()"
        ),
        Ok("20,30".into())
    );
}
