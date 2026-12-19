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
