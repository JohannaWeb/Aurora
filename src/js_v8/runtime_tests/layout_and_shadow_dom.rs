use super::{blank_dom, runtime_with_render_doc};
use crate::html::Parser;
use crate::js_v8::V8Runtime;

#[test]
fn v8_layout_accessors_read_blitz_layout() {
    // Phase 8.2: getBoundingClientRect and the native metric bridge report the
    // real Blitz/Stylo border-box size, not the old 0 stub.
    let dom = Parser::new(
        "<html><body><div id='box' style='width:200px;height:50px'></div></body></html>",
    )
    .parse_document();
    let mut runtime = runtime_with_render_doc(dom);
    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                const el = document.getElementById('box');
                const r = el.getBoundingClientRect();
                return [
                    r.width, r.height,
                    __aurora.__aurora_metric__.call(el, 'offsetWidth'),
                    __aurora.__aurora_metric__.call(el, 'clientHeight'),
                ].join('|');
            })()"#
        ),
        Ok("200|50|200|50".to_string())
    );
}

#[test]
fn v8_offset_position_accessors_read_blitz_layout() {
    // The `offsetTop`/`offsetLeft` getters (installed in v8_post.js) read the
    // real Blitz/Stylo box origin via __aurora_metric__ instead of the old
    // static 0 data property. Position is document-relative.
    let dom = Parser::new(
        "<html><body style='margin:0'><div id='box' style='position:absolute;left:40px;top:60px;width:100px;height:20px'></div></body></html>",
    )
    .parse_document();
    let mut runtime = runtime_with_render_doc(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const el = document.getElementById('box');
                return [el.offsetLeft, el.offsetTop].join('|');
            })()"#
        ),
        Ok("40|60".to_string())
    );
}

#[test]
fn v8_element_from_point_hits_blitz_layout() {
    // Phase 8.2 follow-up: document.elementFromPoint hit-tests the real Blitz
    // layout instead of the old `return null` stub.
    let dom = Parser::new(
        "<html><body><div id='box' style='position:absolute;left:0;top:0;width:200px;height:100px'></div></body></html>",
    )
    .parse_document();
    let mut runtime = runtime_with_render_doc(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const hit = document.elementFromPoint(20, 20);
                return hit ? (hit.id || hit.tagName) : 'null';
            })()"#
        ),
        Ok("box".to_string())
    );
}

#[test]
fn v8_element_from_point_returns_null_without_render_document() {
    let dom = Parser::new("<html><body><div id='box'></div></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string("String(document.elementFromPoint(10, 10))"),
        Ok("null".to_string())
    );
}

#[test]
fn v8_layout_accessors_zero_without_render_document() {
    // No render document attached → no Blitz layout → metrics report 0 (the JS
    // heuristic fallback then takes over in v8_post.js, not exercised here).
    let dom = Parser::new("<html><body><div id='box'></div></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_with_internals(
            r#"(() => {
                const el = document.getElementById('box');
                const r = el.getBoundingClientRect();
                return [r.width, r.height, __aurora.__aurora_metric__.call(el, 'offsetWidth')].join('|');
            })()"#
        ),
        Ok("0|0|0".to_string())
    );
}

#[test]
fn v8_attach_shadow_creates_distinct_shadow_root() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const host = document.createElement('div');
                document.body.appendChild(host);
                const root = host.attachShadow({ mode: 'open' });
                return [
                    root !== host,                 // distinct object
                    host.shadowRoot === root,      // host points back at root
                    root.host === host,            // root points back at host
                    root.parentNode === null,      // shadow root is not a light child
                    root.host === host,            // parentNode read preserved host link
                    root.nodeType === 11,          // DocumentFragment node type
                    root.mode === 'open',
                ].join('|');
            })()"#
        ),
        Ok("true|true|true|true|true|true|true".to_string())
    );
}

#[test]
fn v8_shadow_children_are_not_light_dom_children() {
    // A node appended to the shadow root must not appear among the host's light
    // DOM children, and must appear among the shadow root's children.
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const host = document.createElement('div');
                document.body.appendChild(host);
                const light = document.createElement('p');
                host.appendChild(light);
                const root = host.attachShadow({ mode: 'open' });
                const shadow = document.createElement('span');
                root.appendChild(shadow);
                return [
                    host.childNodes.length,                                // light only
                    Array.prototype.indexOf.call(host.childNodes, shadow), // -1: not light
                    Array.prototype.indexOf.call(host.childNodes, light),  // 0: is light
                    root.childNodes.length,                                // shadow only
                    root.childNodes[0] === shadow,
                ].join('|');
            })()"#
        ),
        Ok("1|-1|0|1|true".to_string())
    );
}

#[test]
fn v8_ids_are_looked_up_within_their_own_tree() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                document.body.innerHTML = '<div id="host"><i id="light"></i></div>';
                const host = document.getElementById('host');
                const root = host.attachShadow({ mode: 'open' });
                root.innerHTML = '<p><b id="inner"></b></p>';
                const fragment = document.createDocumentFragment();
                fragment.append(document.createElement('u'));
                fragment.firstChild.id = 'detached';
                return [
                    root.getElementById('inner') === root.querySelector('b'),
                    root.getElementById('light'),
                    document.getElementById('inner'),
                    fragment.getElementById('detached') === fragment.firstChild,
                    'getElementById' in Element.prototype,
                ].join('|');
            })()"#
        ),
        Ok("true|||true|false".to_string())
    );
}

#[test]
fn v8_query_selector_respects_shadow_boundary() {
    // DOM selector queries use the logical DOM even when a composed Blitz tree
    // is attached: a document/host query sees light-DOM matches, and a
    // shadow-root query sees only its own shadow matches.
    let mut runtime = runtime_with_render_doc(blank_dom());
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const host = document.createElement('div');
                document.body.appendChild(host);
                const light = document.createElement('p');
                light.className = 'target';
                host.appendChild(light);
                const root = host.attachShadow({ mode: 'open' });
                const shadow = document.createElement('p');
                shadow.className = 'target';
                root.appendChild(shadow);
                return [
                    document.querySelectorAll('.target').length, // light only
                    host.querySelectorAll('.target').length,     // light only
                    root.querySelectorAll('.target').length,     // shadow only
                ].join('|');
            })()"#
        ),
        Ok("1|1|1".to_string())
    );
}

#[test]
fn v8_shadow_slot_distribution_assigns_light_children_to_slots() {
    let mut runtime = V8Runtime::new(blank_dom());
    // Intended native behavior: light children are distributed to matching
    // <slot>s and exposed via slot.assignedNodes(). Synthetic shadow has no slot
    // outlets, so this documents the gap rather than current behavior.
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const host = document.createElement('div');
                document.body.appendChild(host);
                const light = document.createElement('span');
                host.appendChild(light);
                const root = host.attachShadow({ mode: 'open' });
                const slot = document.createElement('slot');
                root.appendChild(slot);
                const assigned = typeof slot.assignedNodes === 'function'
                    ? slot.assignedNodes()
                    : [];
                return String(assigned.length === 1 && assigned[0] === light);
            })()"#
        ),
        Ok("true".to_string())
    );
}

#[test]
fn v8_composed_path_includes_shadow_root_between_child_and_host() {
    let mut runtime = V8Runtime::new(blank_dom());
    // Intended native behavior: a composed event dispatched inside a shadow tree
    // exposes the shadow root in its composedPath between the target and the host.
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const host = document.createElement('div');
                document.body.appendChild(host);
                const root = host.attachShadow({ mode: 'open' });
                const child = document.createElement('span');
                root.appendChild(child);
                let sawRoot = false, sawHost = false;
                host.addEventListener('ping', (event) => {
                    const path = event.composedPath();
                    sawRoot = path.indexOf(root) !== -1;
                    sawHost = path.indexOf(host) !== -1;
                });
                child.dispatchEvent(new CustomEvent('ping', { bubbles: true, composed: true }));
                return sawRoot + '|' + sawHost;
            })()"#
        ),
        Ok("true|true".to_string())
    );
}

#[test]
fn shadow_event_paths_retarget_and_hide_closed_trees() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(r#"(() => {
            const host = document.createElement('div');
            document.body.append(host);
            const root = host.attachShadow({mode: 'closed'});
            const inner = document.createElement('button');
            root.append(inner);
            const seen = [];
            root.addEventListener('check', e => seen.push(e.target === inner && e.composedPath().includes(root)));
            host.addEventListener('check', e => seen.push(
                e.target === host && e.eventPhase === Event.AT_TARGET &&
                e.composedPath()[0] === host && !e.composedPath().includes(inner)
            ));
            document.addEventListener('check', e => seen.push(e.target === host));
            inner.dispatchEvent(new Event('check', {bubbles: true}));
            inner.dispatchEvent(new Event('check', {bubbles: true, composed: true}));
            return seen.join(',');
        })()"#),
        Ok("true,true,true,true".into())
    );
}

#[test]
fn slotted_events_visit_the_slot_and_keep_the_light_dom_target() {
    let mut runtime = V8Runtime::new(blank_dom());
    assert_eq!(
        runtime.eval_to_string(r#"(() => {
            const host = document.createElement('div');
            document.body.append(host);
            const root = host.attachShadow({mode: 'open'});
            const slot = document.createElement('slot');
            root.append(slot);
            const text = document.createTextNode('light');
            host.append(text);
            const seen = [];
            slot.addEventListener('check', e => seen.push(e.target === text && e.composedPath()[1] === slot));
            host.addEventListener('check', e => seen.push(e.target === text));
            text.dispatchEvent(new Event('check', {bubbles: true}));
            return [text.assignedSlot === slot, ...seen].join(',');
        })()"#),
        Ok("true,true,true".into())
    );
}
