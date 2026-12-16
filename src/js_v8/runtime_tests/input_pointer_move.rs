use crate::html::Parser;
use crate::js_engine::InputDispatcher;
use crate::js_v8::V8Runtime;

#[test]
fn pointer_moves_fire_boundary_events_then_moves_trusted_with_related_targets() {
    let dom = Parser::new(
        "<html><body><div id='outer'><span id='a'>A</span><span id='b'>B</span></div>\
         <p id='c'>C</p></body></html>",
    )
    .parse_document();
    let find = |id: &str| super::super::selectors::query::find_by_id(&dom, id).unwrap();
    let (a, b, c) = (find("a"), find("b"), find("c"));
    let text_in_a = match &*a.borrow() {
        crate::dom::Node::Element(el) => el.children[0].clone(),
        _ => unreachable!(),
    };
    let mut runtime = V8Runtime::new(dom.clone());
    runtime
        .eval_to_string(
            r#"(() => {
            globalThis.log = [];
            const types = ['pointerover', 'pointerenter', 'pointerout', 'pointerleave',
                'pointermove', 'mouseover', 'mouseenter', 'mouseout', 'mouseleave', 'mousemove'];
            for (const id of ['outer', 'a', 'b', 'c']) {
                for (const type of types) {
                    document.getElementById(id).addEventListener(type, e => {
                        if (e.target !== e.currentTarget) return;
                        const rel = e.relatedTarget ? e.relatedTarget.id || e.relatedTarget.localName : '-';
                        log.push(type + ':' + id + '<' + rel + (e.isTrusted ? '' : ' UNTRUSTED')
                            + (e.clientX === 5 && e.clientY === 7 ? '' : ' @' + e.clientX + ',' + e.clientY)
                            + (type.startsWith('pointer') && e.pointerType !== 'mouse' ? ' ' + e.pointerType : ''));
                    });
                }
            }
            return 'ok';
        })()"#,
        )
        .unwrap();
    let take = |runtime: &mut V8Runtime| {
        runtime
            .eval_to_string("(() => { const l = log.join(' '); log = []; return l; })()")
            .unwrap()
    };

    // Entering from outside the page: over/enter down the chain, then moves.
    // A hit on a text node targets its element.
    runtime.dispatch_pointer_move(None, Some(&text_in_a), 5.0, 7.0, 0);
    assert_eq!(
        take(&mut runtime),
        "pointerover:a<- pointerenter:outer<- pointerenter:a<- \
         mouseover:a<- mouseenter:outer<- mouseenter:a<- pointermove:a<- mousemove:a<-"
    );

    // Same element: only moves.
    runtime.dispatch_pointer_move(Some(&a), Some(&text_in_a), 5.0, 7.0, 0);
    assert_eq!(take(&mut runtime), "pointermove:a<- mousemove:a<-");

    // Sibling inside the shared parent: no leave/enter on the parent.
    runtime.dispatch_pointer_move(Some(&a), Some(&b), 5.0, 7.0, 0);
    assert_eq!(
        take(&mut runtime),
        "pointerout:a<b pointerleave:a<b pointerover:b<a pointerenter:b<a \
         mouseout:a<b mouseleave:a<b mouseover:b<a mouseenter:b<a pointermove:b<- mousemove:b<-"
    );

    // Out of the parent: leave fires innermost first.
    runtime.dispatch_pointer_move(Some(&b), Some(&c), 5.0, 7.0, 0);
    assert_eq!(
        take(&mut runtime),
        "pointerout:b<c pointerleave:b<c pointerleave:outer<c pointerover:c<b pointerenter:c<b \
         mouseout:b<c mouseleave:b<c mouseleave:outer<c mouseover:c<b mouseenter:c<b \
         pointermove:c<- mousemove:c<-"
    );

    // Leaving the page: out/leave only.
    runtime.dispatch_pointer_move(Some(&c), None, 5.0, 7.0, 0);
    assert_eq!(
        take(&mut runtime),
        "pointerout:c<- pointerleave:c<- mouseout:c<- mouseleave:c<-"
    );
    assert!(!runtime.dispatch_pointer_move(None, None, 5.0, 7.0, 0));
}
