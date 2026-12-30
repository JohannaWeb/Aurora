use super::*;
use crate::js_engine::{InputDispatcher, JsRuntime, KeyInput};

const STATE: &str =
    "[navigator.userActivation.isActive, navigator.userActivation.hasBeenActive].join()";

fn key(name: &str, released: bool) -> KeyInput {
    KeyInput {
        key: name.into(),
        code: name.into(),
        released,
        ..Default::default()
    }
}

fn page() -> (V8Runtime, crate::dom::NodePtr) {
    let document = Parser::new("<html><body><p id=p>x</p></body></html>").parse_document();
    let node = super::super::selectors::query::find_by_id(&document, "p").unwrap();
    (V8Runtime::new(document), node)
}

#[test]
fn a_press_activates_the_window_before_its_event() {
    let (mut rt, node) = page();
    rt.execute(&format!(
        "globalThis.seen = []; addEventListener('mousedown', () => seen.push({STATE}))"
    ))
    .unwrap();
    assert_eq!(rt.eval_to_string(STATE).as_deref(), Ok("false,false"));
    // Script can't act as the user.
    rt.execute("document.body.click(); dispatchEvent(new MouseEvent('mousedown'))")
        .unwrap();
    assert_eq!(rt.eval_to_string(STATE).as_deref(), Ok("false,false"));
    rt.dispatch_mouse_down(&node, 1.0, 1.0, 0, 1);
    assert_eq!(rt.eval_to_string(STATE).as_deref(), Ok("true,true"));
    assert_eq!(
        rt.eval_to_string("seen.join('|')").as_deref(),
        Ok("false,false|true,true")
    );
}

#[test]
fn keys_activate_except_escape_and_releases() {
    let (mut rt, _) = page();
    rt.dispatch_key(&key("Escape", false));
    rt.dispatch_key(&key("a", true));
    assert_eq!(rt.eval_to_string(STATE).as_deref(), Ok("false,false"));
    rt.dispatch_key(&key("a", false));
    assert_eq!(rt.eval_to_string(STATE).as_deref(), Ok("true,true"));
}

#[test]
fn activation_wears_off_but_is_remembered() {
    let (mut rt, _) = page();
    let past = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(6));
    rt.registry.last_activation.set(past);
    assert_eq!(rt.eval_to_string(STATE).as_deref(), Ok("false,true"));
}

#[test]
fn same_origin_frames_are_activated_too() {
    let (mut rt, node) = page();
    let state = "Array.from(document.querySelectorAll('iframe'), f => \
        f.contentWindow.navigator.userActivation.hasBeenActive).join()";
    rt.execute("document.body.append(document.createElement('iframe'))")
        .unwrap();
    assert_eq!(rt.eval_to_string(state).as_deref(), Ok("false"));
    rt.dispatch_mouse_down(&node, 1.0, 1.0, 0, 1);
    // One made later starts out untouched.
    rt.execute("document.body.append(document.createElement('iframe'))")
        .unwrap();
    assert_eq!(rt.eval_to_string(state).as_deref(), Ok("true,false"));
}

#[test]
fn the_interface_looks_like_chromes() {
    let (mut rt, _) = page();
    for (expression, expected) in [
        (
            "navigator.userActivation === navigator.userActivation && navigator.userActivation",
            "[object UserActivation]",
        ),
        (
            "Object.keys(UserActivation.prototype)",
            "hasBeenActive,isActive",
        ),
        ("Object.keys(window).includes('UserActivation')", "false"),
        (
            "new UserActivation",
            "TypeError: Failed to construct 'UserActivation': Illegal constructor",
        ),
        (
            "UserActivation.prototype.isActive",
            "TypeError: Illegal invocation",
        ),
        (
            "Navigator.prototype.userActivation",
            "TypeError: Illegal invocation",
        ),
    ] {
        let source = format!("try {{ String({expression}) }} catch (e) {{ String(e) }}");
        assert_eq!(
            rt.eval_to_string(&source).as_deref(),
            Ok(expected),
            "{expression}"
        );
    }
}
