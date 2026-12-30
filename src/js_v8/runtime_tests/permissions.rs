use super::*;
use crate::js_engine::{EventLoopScheduler, JsRuntime};

/// What each promise settles with; except for the state, which is Aurora's
/// own, the answers are Chrome's.
fn check(cases: &[(&str, &str)]) {
    let mut rt = V8Runtime::new(blank_dom());
    for (expression, expected) in cases {
        rt.execute(&format!(
            "globalThis.answer = 'pending';
             (async () => String(await ({expression})))().then(v => answer = v, e => answer = String(e))"
        ))
        .unwrap();
        rt.tick(std::time::Instant::now());
        assert_eq!(
            rt.eval_to_string("answer").as_deref(),
            Ok(*expected),
            "{expression}"
        );
    }
}

#[test]
fn aurora_grants_only_writing_to_the_clipboard() {
    check(&[(
        "Promise.all(['geolocation', 'notifications', 'camera', 'clipboard-read', 'clipboard-write', 'push', 'midi'].map(
            name => navigator.permissions.query({ name }).then(p => p.name + ':' + p.state)))",
        "geolocation:denied,notifications:denied,camera:denied,clipboard-read:denied,clipboard-write:granted,push:denied,midi:denied",
    )]);
}

#[test]
fn a_status_is_a_new_event_target() {
    check(&[
        ("navigator.permissions.query({ name: 'midi' })", "[object PermissionStatus]"),
        (
            "(async () => { const q = () => navigator.permissions.query({ name: 'midi' }), p = await q();
                let heard = 0; const before = p.onchange, f = () => heard++;
                p.addEventListener('change', f); p.dispatchEvent(new Event('change'));
                p.onchange = f; const kept = p.onchange === f; p.onchange = 1;
                return [p instanceof EventTarget, p === await q(), heard, before, kept, p.onchange] })()",
            "true,false,1,,true,",
        ),
        ("Object.keys(PermissionStatus.prototype).sort()", "name,onchange,state"),
        ("Object.getPrototypeOf(PermissionStatus) === EventTarget", "true"),
        ("new PermissionStatus", "TypeError: Failed to construct 'PermissionStatus': Illegal constructor"),
        ("PermissionStatus.prototype.state", "TypeError: Illegal invocation"),
        ("Object.getOwnPropertyDescriptor(PermissionStatus.prototype, 'state').get.call(document.body)", "TypeError: Illegal invocation"),
    ]);
}

#[test]
fn bad_queries_reject() {
    let error =
        |message: &str| format!("TypeError: Failed to execute 'query' on 'Permissions': {message}");
    let name = "Failed to read the 'name' property from 'PermissionDescriptor'";
    check(&[
        (
            "navigator.permissions.query()",
            &error("1 argument required, but only 0 present."),
        ),
        (
            "navigator.permissions.query(undefined)",
            &error("parameter 1 is not of type 'object'."),
        ),
        (
            "navigator.permissions.query('x')",
            &error("parameter 1 is not of type 'object'."),
        ),
        (
            "navigator.permissions.query({})",
            &error(&format!("{name}: Required member is undefined.")),
        ),
        (
            "navigator.permissions.query({ name: 'nonsense' })",
            &error(&format!(
                "{name}: The provided value 'nonsense' is not a valid enum value of type PermissionName."
            )),
        ),
        (
            "Permissions.prototype.query.call({}, { name: 'midi' })",
            &error("Illegal invocation"),
        ),
        (
            "navigator.permissions.query({ get name() { throw new RangeError('mine') } })",
            "RangeError: mine",
        ),
        (
            "Object.prototype.toString.call(navigator.permissions.query())",
            "[object Promise]",
        ),
    ]);
}
