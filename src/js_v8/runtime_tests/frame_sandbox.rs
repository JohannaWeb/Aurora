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
