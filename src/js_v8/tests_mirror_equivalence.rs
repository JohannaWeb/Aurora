use std::cell::RefCell;
use std::rc::Rc;

use crate::blitz_document::BlitzDocument;
use crate::dom::change::{MirrorError, RenderSink};
use crate::dom::{Node, edit};
use crate::html::Parser;
use crate::identity::{Capabilities, Identity, IdentityKind};
use crate::js_engine::JsRuntime;

use super::V8Runtime;

fn test_identity() -> Identity {
    Identity::new(
        "did:aurora:mirror-equiv".to_string(),
        "mirror-equiv".to_string(),
        IdentityKind::Human,
        Capabilities::sandboxed(),
    )
}

fn assert_mirror_matches_fresh_projection(dom: &crate::dom::NodePtr, mirror: &BlitzDocument) {
    mirror
        .validate_mirror_integrity()
        .expect("incremental mirror integrity must hold");
    let fresh = BlitzDocument::try_from_dom(dom, None, &test_identity(), 800, 600)
        .expect("fresh Blitz projection");
    assert_eq!(
        mirror.normalized_structure_snapshot(),
        fresh.normalized_structure_snapshot(),
        "incremental mirror structure diverged from fresh projection"
    );
}

#[test]
fn incremental_mirror_matches_fresh_projection_after_moves_fragments_replacements_and_slots() {
    let dom = Parser::new("<html><body><div id='root'></div></body></html>").parse_document();
    let mirror = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom.clone(), Some(mirror.clone()));

    let scripts = [
        // Fragment insertion
        r#"
        var root = document.getElementById('root');
        var frag = document.createDocumentFragment();
        var a = document.createElement('section'); a.id = 'a'; a.textContent = 'A';
        var b = document.createElement('section'); b.id = 'b'; b.textContent = 'B';
        var c = document.createElement('section'); c.id = 'c'; c.textContent = 'C';
        frag.appendChild(a); frag.appendChild(b); frag.appendChild(c);
        root.appendChild(frag);
        "#,
        // Sibling move + self-insertBefore + self-replaceChild + sibling replaceChild
        r#"
        root.insertBefore(c, a);
        root.insertBefore(a, a);
        root.replaceChild(b, b);
        var d = document.createElement('article'); d.id = 'd'; d.setAttribute('data-k', '1');
        root.replaceChild(d, c);
        "#,
        // replaceChildren
        r#"
        var host = document.createElement('div'); host.id = 'host';
        var s1 = document.createElement('span'); s1.setAttribute('slot', 'top'); s1.textContent = 'one';
        var s2 = document.createElement('span'); s2.setAttribute('slot', 'bottom'); s2.textContent = 'two';
        host.replaceChildren(s1, s2);
        root.replaceChildren(host);
        "#,
        // Shadow root + slot reassignment
        r#"
        var sr = host.attachShadow({ mode: 'open' });
        var slotTop = document.createElement('slot'); slotTop.setAttribute('name', 'top');
        var slotBot = document.createElement('slot'); slotBot.setAttribute('name', 'bottom');
        sr.appendChild(slotTop); sr.appendChild(slotBot);
        s1.setAttribute('slot', 'bottom');
        s2.setAttribute('slot', 'top');
        "#,
    ];

    for script in scripts {
        runtime.execute(script).unwrap();
        assert_mirror_matches_fresh_projection(&dom, &mirror.borrow());
    }
}

#[test]
fn custom_element_disconnect_and_reconnect_stamps_only_once() {
    let dom = Parser::new("<html><body><div id='a'></div><div id='b'></div></body></html>")
        .parse_document();
    let mirror = Rc::new(RefCell::new(
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).unwrap(),
    ));
    let mut runtime = V8Runtime::with_render_document(dom.clone(), Some(mirror.clone()));

    let result = runtime.eval_to_string(
        r#"(() => {
            class SingleStampEl extends HTMLElement {
                constructor() {
                    super();
                    this._stamped = false;
                    this.connectCount = 0;
                    this.disconnectCount = 0;
                }
                connectedCallback() {
                    this.connectCount++;
                    if (!this._stamped) {
                        this._stamped = true;
                        const span = document.createElement('span');
                        span.textContent = 'stamped';
                        this.appendChild(span);
                    }
                }
                disconnectedCallback() {
                    this.disconnectCount++;
                }
            }
            customElements.define('single-stamp-el', SingleStampEl);
            const el = document.createElement('single-stamp-el');
            const a = document.getElementById('a');
            const b = document.getElementById('b');
            a.appendChild(el);
            a.removeChild(el);
            b.appendChild(el);
            return [el.connectCount, el.disconnectCount, el.childNodes.length].join('|');
        })()"#,
    );
    assert_eq!(result, Ok("2|1|1".to_string()));
    assert_mirror_matches_fresh_projection(&dom, &mirror.borrow());
}

#[test]
fn blitz_render_sink_applies_dom_edits_and_rejects_stale_render_handles() {
    let dom = Parser::new("<html><body><div id='box'></div></body></html>").parse_document();
    let mut doc_v1 =
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).expect("doc v1");

    let box_el = {
        let html = match &*dom.borrow() {
            Node::Document { children, .. } => children[0].clone(),
            _ => unreachable!(),
        };
        let body = match &*html.borrow() {
            Node::Element(el) => el.children.last().unwrap().clone(),
            _ => unreachable!(),
        };
        match &*body.borrow() {
            Node::Element(el) => el.children[0].clone(),
            _ => unreachable!(),
        }
    };

    let handle_v1 = doc_v1.render_node_id(&box_el).expect("render handle v1");
    assert!(doc_v1.resolve_render_node_id(handle_v1).is_ok());

    let child = Node::element("p", Vec::new());
    let changes = edit::append_child(&box_el, &child).expect("edit append");
    doc_v1.apply_change_set(&changes).expect("sink apply");
    assert_mirror_matches_fresh_projection(&dom, &doc_v1);

    // A replaced snapshot has a new generation and must reject handles minted by v1.
    let doc_v2 =
        BlitzDocument::try_from_dom(&dom, None, &test_identity(), 800, 600).expect("doc v2");
    assert_eq!(
        doc_v2.resolve_render_node_id(handle_v1),
        Err(MirrorError::StaleRenderHandle)
    );
}
