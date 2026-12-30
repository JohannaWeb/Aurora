use super::{V8Runtime, blank_dom};
use crate::js_engine::{EventLoopScheduler, NavigationHost};

#[test]
fn sandbox_separates_opaque_origins_and_blocks_scripts_without_permission() {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://frames.test/");
    assert_eq!(
        runtime.eval_to_string(r#"
            const opaque = document.createElement('iframe');
            opaque.sandbox = '';
            opaque.srcdoc = '<p>opaque</p>';
            document.body.append(opaque);
            const view = opaque.contentWindow;
            let inaccessible = false;
            try { void view.document; } catch (_) { inaccessible = true; }

            const sameOrigin = document.createElement('iframe');
            sameOrigin.sandbox = 'allow-same-origin';
            sameOrigin.srcdoc = '<script>window.parsedScriptRan = true</script><div id="inside"></div>';
            document.body.append(sameOrigin);
            const script = sameOrigin.contentDocument.createElement('script');
            script.textContent = 'window.dynamicScriptRan = true';
            sameOrigin.contentDocument.body.append(script);
            sameOrigin.contentWindow.setTimeout('window.timerScriptRan = true', 0);

            view !== null && opaque.contentDocument === null && inaccessible &&
                sameOrigin.contentDocument.getElementById('inside') !== null;
        "#),
        Ok("true".into())
    );
    runtime.tick(crate::clock::now());
    assert_eq!(
        runtime.eval_to_string(
            r#"
            sameOrigin.contentWindow.parsedScriptRan === undefined &&
                sameOrigin.contentWindow.timerScriptRan === undefined &&
                sameOrigin.contentWindow.dynamicScriptRan === undefined;
        "#
        ),
        Ok("true".into())
    );
}

#[test]
fn import_node_copies_into_the_target_document_and_adopt_node_detaches() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(r#"
            const iframe = document.createElement('iframe');
            document.body.append(iframe);
            const child = iframe.contentDocument;
            const source = child.createElement('article');
            source.innerHTML = '<p>text</p><template><span>inert</span></template>';
            child.body.append(source);
            const shallow = document.importNode(source);
            const deep = document.importNode(source, true);
            const stays = source.parentNode === child.body && source.ownerDocument === child;
            child.adoptNode(source);
            shallow.childNodes.length === 0 && deep.ownerDocument === document &&
                deep.firstChild.ownerDocument === document && deep.firstChild.textContent === 'text' &&
                deep.lastChild.content.firstChild.textContent === 'inert' && deep instanceof HTMLElement &&
                stays && source.parentNode === null && source.ownerDocument === child;
        "#),
        Ok("true".into())
    );
}

#[test]
#[cfg(not(windows))]
fn blob_frame_load_waits_for_nested_browsing_contexts() {
    use crate::js_engine::JsRuntime;
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url("https://frames.test/");
    runtime
        .eval_to_string(
            r#"
        const frame = document.createElement('iframe');
        const url = URL.createObjectURL(new Blob([
            '<iframe srcdoc="<iframe name=grandchild></iframe>"></iframe>'
        ], {type: 'text/html'}));
        frame.src = url;
        let loaded = null;
        frame.onload = () => {
            const outer = frame.contentWindow;
            const inner = outer[0];
            loaded = frame.contentWindow.length === 1 &&
                frame.contentWindow[0].length === 1 &&
                frame.contentWindow[0].grandchild === frame.contentWindow[0][0] &&
                frame.contentWindow.origin === location.origin && frame.contentDocument.URL === url;
            frame.remove();
            loaded = loaded && outer.length === 0 && inner.length === 0;
        };
        document.body.append(frame);
    "#,
        )
        .unwrap();
    runtime.fire_dom_content_loaded();
    for _ in 0..8 {
        runtime.tick(crate::clock::now());
    }
    assert_eq!(runtime.eval_to_string("loaded"), Ok("true".into()));
}

#[test]
fn child_classic_script_load_blocks_following_inline_script() {
    use std::io::{BufRead, BufReader, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        assert!(line.starts_with("GET /dir/script.js "));
        let code = "window.order = ['external', document.currentScript.tagName]";
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{code}", code.len()).unwrap();
    });
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.set_document_url(&format!("http://127.0.0.1:{port}/dir/parent"));
    runtime
        .eval_to_string(
            r#"
        const frame = document.createElement('iframe');
        frame.srcdoc = '<script src="script.js"></script><script>order.push("inline");</script>';
        let orderAtLoad;
        frame.onload = () => orderAtLoad = frame.contentWindow.order.join('|');
        document.body.append(frame);
    "#,
        )
        .unwrap();
    let start = std::time::Instant::now();
    while runtime.has_pending_loads() && start.elapsed() < std::time::Duration::from_secs(5) {
        runtime.tick(crate::clock::now());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        runtime.eval_to_string("orderAtLoad"),
        Ok("external|SCRIPT|inline".into())
    );
}
