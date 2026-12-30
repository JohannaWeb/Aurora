use super::{Dom, Scope};
use super::{attribute, document, html_name, set_attribute};
use crate::dom::NodePtr;
use crate::js_v8::bindings::{Fallible, FocusOptions, HTMLOrSVGElementMembers};
use crate::js_v8::editing;
use crate::js_v8::form_associated::is_actually_disabled;
use crate::js_v8::node_create::{create_js_node, parent_of, v8_str};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::tree::mutation;
use std::rc::Rc;

// --- Focus -------------------------------------------------------------------
// <https://html.spec.whatwg.org/multipage/interaction.html#focus>, simplified:
// one focused element per document, no sequential navigation yet.

/// Elements focusable without a tabindex attribute.
fn focusable_by_default(node: &NodePtr) -> bool {
    let is = |name, expected| {
        attribute(node, name).is_some_and(|value| value.eq_ignore_ascii_case(expected))
    };
    match &*html_name(node) {
        "input" => !is("type", "hidden") && !is_actually_disabled(node),
        "select" | "textarea" | "button" => !is_actually_disabled(node),
        "iframe" | "summary" => true,
        _ if node.is_link() => true,
        _ => node.has_attribute("contenteditable") && !is("contenteditable", "false"),
    }
}

fn parsed_tab_index(node: &NodePtr) -> Option<i32> {
    attribute(node, "tabindex")?.trim().parse().ok()
}

/// Whether focusing `node` would succeed: an element that is focusable by
/// default or has a valid tabindex.
pub(super) fn is_focusable(node: &NodePtr) -> bool {
    node.is_element() && (parsed_tab_index(node).is_some() || focusable_by_default(node))
}

/// Constructs a trusted DOM event via `ctor_name` and dispatches it on `target`.
/// Returns false if a listener cancelled it.
pub(in crate::js_v8) fn dispatch_trusted_event(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    target: &NodePtr,
    ctor_name: &str,
    event_type: &str,
    init: v8::Local<v8::Object>,
) -> bool {
    let document = document(registry, target);
    let wrapper = create_js_node(scope, target.clone(), registry, &document);
    let global = scope.get_current_context().global(scope);
    let ctor_key = v8_str(scope, ctor_name);
    let Some(constructor) = global
        .get(scope, ctor_key.into())
        .and_then(|v| v8::Local::<v8::Function>::try_from(v).ok())
    else {
        return true;
    };
    let event_name = v8_str(scope, event_type);
    let Some(event) = constructor.new_instance(scope, &[event_name.into(), init.into()]) else {
        return true;
    };
    crate::js_v8::internals::trust_event(scope, event);
    let dispatch_key = v8_str(scope, "dispatchEvent");
    wrapper
        .get(scope, dispatch_key.into())
        .and_then(|v| v8::Local::<v8::Function>::try_from(v).ok())
        .and_then(|dispatch| dispatch.call(scope, wrapper.into(), &[event.into()]))
        .is_none_or(|allowed| allowed.boolean_value(scope))
}

/// Fires a trusted FocusEvent at `target` through its JS EventTarget.
fn fire_focus_event(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    target: &NodePtr,
    event_type: &str,
    bubbles: bool,
    related: Option<&NodePtr>,
) {
    let document = document(registry, target);
    let init = v8::Object::new(scope);
    let related: v8::Local<v8::Value> = match related {
        Some(node) => create_js_node(scope, node.clone(), registry, &document).into(),
        None => v8::null(scope).into(),
    };
    for (name, value) in [
        ("bubbles", v8::Boolean::new(scope, bubbles).into()),
        ("composed", v8::Boolean::new(scope, true).into()),
        ("relatedTarget", related),
    ] {
        let key = v8_str(scope, name);
        init.set(scope, key.into(), value);
    }
    dispatch_trusted_event(scope, registry, target, "FocusEvent", event_type, init);
}

/// Fires a trusted basic `Event` at `target`.
pub(super) fn fire_simple_event(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    target: &NodePtr,
    event_type: &str,
    bubbles: bool,
) {
    let init = v8::Object::new(scope);
    for (name, value) in [("bubbles", bubbles), ("composed", true)] {
        let key = v8_str(scope, name);
        let value = v8::Boolean::new(scope, value);
        init.set(scope, key.into(), value.into());
    }
    dispatch_trusted_event(scope, registry, target, "Event", event_type, init);
}

/// Fires a trusted `Event` that neither bubbles nor leaves a shadow tree.
pub(in crate::js_v8) fn fire_event(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    target: &NodePtr,
    event_type: &str,
) {
    let init = v8::Object::new(scope);
    dispatch_trusted_event(scope, registry, target, "Event", event_type, init);
}

/// Moves focus to `new` (or nowhere), firing blur/focusout on the old element
/// and focus/focusin on the new one, and syncing focus to the renderer.
pub(super) fn set_focus(scope: Scope, registry: &Rc<NodeRegistry>, new: Option<NodePtr>) {
    let old = registry.focused.borrow().clone();
    if let Some(old) = old.filter(|old| Some(old) != new.as_ref()) {
        editing::commit_change(scope, registry, &old);
    }
    let old = registry.focused.borrow().clone();
    if match (&old, &new) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    } {
        return;
    }
    *registry.focused.borrow_mut() = new.clone();
    if let Some(render) = registry.render_document() {
        render.borrow_mut().set_focus_node(new.as_ref());
    }
    if let Some(field) = new.as_ref().filter(|new| editing::is_text_control(new)) {
        editing::show(registry, field);
    }
    if let Some(old) = &old {
        fire_focus_event(scope, registry, old, "blur", false, new.as_ref());
        fire_focus_event(scope, registry, old, "focusout", true, new.as_ref());
    }
    if let Some(new) = &new {
        fire_focus_event(scope, registry, new, "focus", false, old.as_ref());
        fire_focus_event(scope, registry, new, "focusin", true, old.as_ref());
    }
}

/// <https://html.spec.whatwg.org/multipage/interaction.html#focus-fixup-rule>:
/// the focused element loses the focus, without events, when the subtree
/// `removed` leaves the page with it.
pub(in crate::js_v8) fn removing(registry: &NodeRegistry, removed: &NodePtr) {
    let mut current = registry.focused.borrow().clone();
    while let Some(node) = current {
        if node == *removed {
            *registry.focused.borrow_mut() = None;
            if let Some(render) = registry.render_document() {
                render.borrow_mut().set_focus_node(None);
            }
            return;
        }
        // Through shadow roots, whose parent is their host
        current = node.parent();
    }
}

/// The page as a whole gained or lost the keyboard. The focused element stays
/// the same; it and the window hear about it, innermost first when leaving:
/// <https://html.spec.whatwg.org/multipage/interaction.html#focus-update-steps>
pub(in crate::js_v8) fn fire_system_focus(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    focused: bool,
) {
    let element = registry.focused.borrow().clone();
    let window = |scope: Scope, event_type: &str| {
        crate::js_v8::history::fire_at_window(scope, "FocusEvent", event_type, &[]);
    };
    if focused {
        window(scope, "focus");
    }
    if let Some(element) = &element {
        let (first, second) = if focused {
            ("focus", "focusin")
        } else {
            ("blur", "focusout")
        };
        fire_focus_event(scope, registry, element, first, false, None);
        fire_focus_event(scope, registry, element, second, true, None);
    }
    if !focused {
        window(scope, "blur");
    }
}

/// Focus after a click: the nearest focusable inclusive ancestor of `target`
/// (crossing shadow roots to their hosts), or nothing.
pub(in crate::js_v8) fn focus_from_click(
    scope: Scope,
    registry: &Rc<NodeRegistry>,
    target: &NodePtr,
) {
    let mut current = Some(target.clone());
    while let Some(node) = current {
        if is_focusable(&node) {
            return set_focus(scope, registry, Some(node));
        }
        current = parent_of(&node).or_else(|| node.shadow_host());
    }
    set_focus(scope, registry, None);
}

/// The element that keys go to when nothing has the focus.
pub(in crate::js_v8) fn body_or_root(registry: &NodeRegistry) -> Option<NodePtr> {
    let document = registry.document.borrow().clone()?;
    let root = super::element_children(&document).next()?;
    let body = super::element_children(&root).find(|child| child.is_tag("body"));
    Some(body.unwrap_or(root))
}

/// Moves the focus to the element if it can have it.
pub(super) fn focus_element(scope: Scope, registry: &Rc<NodeRegistry>, element: &NodePtr) {
    if is_focusable(element) && mutation::is_connected_to(&document(registry, element), element) {
        set_focus(scope, registry, Some(element.clone()));
    }
}

impl HTMLOrSVGElementMembers for Dom {
    /// <https://html.spec.whatwg.org/multipage/interaction.html#dom-tabindex>:
    /// the attribute's value, else 0 for elements focusable by default, -1
    /// otherwise.
    fn tab_index(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<i32> {
        let default = if focusable_by_default(this) { 0 } else { -1 };
        Ok(parsed_tab_index(this).unwrap_or(default))
    }

    fn set_tab_index(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: i32,
    ) -> Fallible<()> {
        set_attribute(registry, this, "tabindex", &value.to_string());
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/interaction.html#dom-focus>:
    /// a no-op unless the element is connected and focusable.
    fn focus(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        _options: FocusOptions,
    ) -> Fallible<()> {
        focus_element(scope, registry, this);
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/interaction.html#dom-blur>
    fn blur(scope: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<()> {
        let focused = registry.focused.borrow().clone();
        if focused.is_some_and(|f| f == *this) {
            set_focus(scope, registry, None);
        }
        Ok(())
    }
}
