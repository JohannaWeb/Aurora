use super::V8Runtime;
use crate::dom::NodePtr;
use crate::html::Parser;
use std::rc::Rc;

fn fresh_dom() -> NodePtr {
    let dom = Parser::new("<!doctype html><html><body><div id='root'></div></body></html>")
        .parse_document();
    crate::dom::reparent_subtree(&dom);
    dom
}

fn exercise_native_owners(runtime: &mut V8Runtime, label: &str) {
    let script = format!(
        r#"(() => {{
            globalThis.label = {label:?};
            const root = document.getElementById('root');
            const el = document.createElement('span');
            el.setAttribute('style', 'color: red');
            el.style.width = '24px';
            el.classList.add('alpha', 'beta');
            const cs = getComputedStyle(el);
            const _ = cs.color + cs.getPropertyValue('width') + el.attributes.length;
            root.appendChild(el);
            const mo = new MutationObserver(() => {{}});
            mo.observe(root, {{ childList: true, attributes: true, subtree: true }});
            el.setAttribute('data-k', 'v');
            setTimeout(() => {{}}, 100);
            requestAnimationFrame(() => {{}});
            performance.mark('m1');
            window.addEventListener('ping', () => {{}});
            return el.style.color + '|' + el.style.width + '|' + el.classList.contains('alpha');
        }})()"#
    );
    assert_eq!(runtime.eval_to_string(&script), Ok("red|24px|true".into()));
}

#[test]
fn interleaved_tabs_with_styles_and_computed_styles_drop_all_native_owners() {
    let dom1 = fresh_dom();
    let dom2 = fresh_dom();
    let dom3 = fresh_dom();

    let w_dom1 = Rc::downgrade(&dom1);
    let w_dom2 = Rc::downgrade(&dom2);
    let w_dom3 = Rc::downgrade(&dom3);

    let mut first = V8Runtime::new(dom1);
    let mut second = V8Runtime::new(dom2);
    let mut third = V8Runtime::new(dom3);

    let (reg1, win1, net1) = first.weak_owners();
    let (reg2, win2, net2) = second.weak_owners();
    let (reg3, win3, net3) = third.weak_owners();

    exercise_native_owners(&mut first, "first");
    exercise_native_owners(&mut second, "second");
    exercise_native_owners(&mut third, "third");

    // Drop out of order: middle, oldest, newest.
    drop(second);
    assert!(reg2.upgrade().is_none(), "second NodeRegistry leaked");
    assert!(win2.upgrade().is_none(), "second WindowCapture leaked");
    assert!(net2.upgrade().is_none(), "second NetworkTasks leaked");
    assert!(w_dom2.upgrade().is_none(), "second DOM root leaked");

    // Survivors stay fully functional.
    assert_eq!(first.eval_to_string("label"), Ok("first".into()));
    assert_eq!(third.eval_to_string("label"), Ok("third".into()));

    drop(first);
    assert!(reg1.upgrade().is_none(), "first NodeRegistry leaked");
    assert!(win1.upgrade().is_none(), "first WindowCapture leaked");
    assert!(net1.upgrade().is_none(), "first NetworkTasks leaked");
    assert!(w_dom1.upgrade().is_none(), "first DOM root leaked");

    assert_eq!(third.eval_to_string("label"), Ok("third".into()));

    drop(third);
    assert!(reg3.upgrade().is_none(), "third NodeRegistry leaked");
    assert!(win3.upgrade().is_none(), "third WindowCapture leaked");
    assert!(net3.upgrade().is_none(), "third NetworkTasks leaked");
    assert!(w_dom3.upgrade().is_none(), "third DOM root leaked");
}

#[test]
fn hundred_open_close_cycles_leave_zero_live_native_owners() {
    let mut weak_registries = Vec::with_capacity(100);
    let mut weak_windows = Vec::with_capacity(100);
    let mut weak_networks = Vec::with_capacity(100);
    let mut weak_doms = Vec::with_capacity(100);

    for i in 0..100 {
        let dom = fresh_dom();
        weak_doms.push(Rc::downgrade(&dom));
        let mut runtime = V8Runtime::new(dom);
        let (reg, win, net) = runtime.weak_owners();
        weak_registries.push(reg);
        weak_windows.push(win);
        weak_networks.push(net);
        exercise_native_owners(&mut runtime, &format!("tab-{i}"));
        drop(runtime);
    }

    let live_registries = weak_registries
        .iter()
        .filter(|w| w.upgrade().is_some())
        .count();
    let live_windows = weak_windows
        .iter()
        .filter(|w| w.upgrade().is_some())
        .count();
    let live_networks = weak_networks
        .iter()
        .filter(|w| w.upgrade().is_some())
        .count();
    let live_doms = weak_doms.iter().filter(|w| w.upgrade().is_some()).count();

    assert_eq!(live_registries, 0, "leaked NodeRegistry instances");
    assert_eq!(live_windows, 0, "leaked WindowCapture instances");
    assert_eq!(live_networks, 0, "leaked NetworkTasks instances");
    assert_eq!(live_doms, 0, "leaked DOM roots");
}

#[test]
fn native_receivers_reject_mismatched_brands_with_type_error() {
    let mut runtime = V8Runtime::new(fresh_dom());
    let result = runtime
        .eval_to_string(
            r#"(() => {
                const el = document.createElement('div');
                const st = el.style;
                const cs = getComputedStyle(el);
                const err = (fn) => {
                    try { fn(); return 'ok'; } catch (e) { return e.name; }
                };
                return [
                    err(() => st.getPropertyValue.call(el, 'color')),
                    err(() => st.getPropertyValue.call(cs, 'color')),
                    err(() => st.getPropertyValue.call({}, 'color')),
                    err(() => cs.getPropertyValue.call(el, 'color')),
                    err(() => cs.getPropertyValue.call(st, 'color')),
                    err(() => el.classList.add.call(st, 'x')),
                    err(() => el.classList.add.call({}, 'x')),
                ].join('|');
            })()"#,
        )
        .expect("script should succeed");
    assert_eq!(
        result,
        "TypeError|TypeError|TypeError|TypeError|TypeError|TypeError|TypeError"
    );
}
