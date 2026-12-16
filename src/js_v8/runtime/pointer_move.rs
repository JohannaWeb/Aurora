//! Pointer movement over the page. When the element under the cursor
//! changes, the boundary events fire (UI Events §4.3.3, Pointer Events §4.1):
//! `pointerout`/`pointerleave` on the old element, `pointerover`/
//! `pointerenter` on the new one, then their mouse counterparts. Every
//! movement over an element then fires `pointermove` and `mousemove`.

use std::rc::Rc;

use crate::dom::{Node, NodePtr, ShadowTreeBackend, SyntheticShadowTreeBackend, parent_ptr};

use super::super::node_create::create_js_node;
use super::{V8Runtime, exception_message, v8_str};

/// The parent in the flat tree: a shadow root steps out to its host.
fn flat_parent(node: &NodePtr) -> Option<NodePtr> {
    parent_ptr(node).or_else(|| SyntheticShadowTreeBackend.host_for_shadow_root(node))
}

fn is_element(node: &NodePtr) -> bool {
    matches!(&*node.borrow(), Node::Element(_))
}

/// The element a hit lands on: a text node's nearest element ancestor.
fn element_target(node: &NodePtr) -> Option<NodePtr> {
    let mut cur = Some(node.clone());
    while let Some(node) = cur {
        if is_element(&node) {
            return Some(node);
        }
        cur = flat_parent(&node);
    }
    None
}

/// `node` and its element ancestors, innermost first.
fn element_chain(node: Option<&NodePtr>) -> Vec<NodePtr> {
    let mut chain = Vec::new();
    let mut cur = node.cloned();
    while let Some(node) = cur {
        if is_element(&node) {
            chain.push(node.clone());
        }
        cur = flat_parent(&node);
    }
    chain
}

fn same(a: Option<&NodePtr>, b: Option<&NodePtr>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn global_fn<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    global: v8::Local<'s, v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Function>> {
    let key = v8_str(scope, name);
    global
        .get(scope, key.into())
        .and_then(|v| v8::Local::<v8::Function>::try_from(v).ok())
}

fn global_number(
    scope: &mut v8::PinScope<'_, '_>,
    global: v8::Local<v8::Object>,
    name: &str,
) -> f64 {
    let key = v8_str(scope, name);
    global
        .get(scope, key.into())
        .and_then(|v| v.number_value(scope))
        .unwrap_or(0.0)
}

fn set_prop<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) {
    let key = v8_str(scope, name);
    obj.set(scope, key.into(), value);
}

/// One event to fire: its type, target and related target.
struct Fire<'a> {
    pointer: bool,
    kind: &'static str,
    target: &'a NodePtr,
    related: Option<&'a NodePtr>,
}

impl V8Runtime {
    /// Moves the pointer from the element it was over (`from`, a hit-test
    /// result or `None` off the page) to `to`, at viewport coordinates.
    /// Returns whether page script ran.
    pub(super) fn move_pointer(
        &mut self,
        from: Option<&NodePtr>,
        to: Option<&NodePtr>,
        client: (f32, f32),
        modifiers: u32,
    ) -> bool {
        let from = from.and_then(element_target);
        let to = to.and_then(element_target);
        if from.is_none() && to.is_none() {
            return false;
        }
        let mut fires: Vec<Fire> = Vec::new();
        let changed = !same(from.as_ref(), to.as_ref());
        let (from_chain, to_chain) = if changed {
            (element_chain(from.as_ref()), element_chain(to.as_ref()))
        } else {
            (Vec::new(), Vec::new())
        };
        if changed {
            let shared =
                |chain: &[NodePtr], node: &NodePtr| chain.iter().any(|n| Rc::ptr_eq(n, node));
            let leaving: Vec<&NodePtr> = from_chain
                .iter()
                .filter(|n| !shared(&to_chain, n))
                .collect();
            let mut entering: Vec<&NodePtr> = to_chain
                .iter()
                .filter(|n| !shared(&from_chain, n))
                .collect();
            entering.reverse();
            for pointer in [true, false] {
                let (out, leave, over, enter) = if pointer {
                    ("pointerout", "pointerleave", "pointerover", "pointerenter")
                } else {
                    ("mouseout", "mouseleave", "mouseover", "mouseenter")
                };
                if let Some(from) = from.as_ref() {
                    fires.push(Fire {
                        pointer,
                        kind: out,
                        target: from,
                        related: to.as_ref(),
                    });
                    for node in &leaving {
                        fires.push(Fire {
                            pointer,
                            kind: leave,
                            target: node,
                            related: to.as_ref(),
                        });
                    }
                }
                if let Some(to) = to.as_ref() {
                    fires.push(Fire {
                        pointer,
                        kind: over,
                        target: to,
                        related: from.as_ref(),
                    });
                    for node in &entering {
                        fires.push(Fire {
                            pointer,
                            kind: enter,
                            target: node,
                            related: from.as_ref(),
                        });
                    }
                }
            }
        }
        if let Some(to) = to.as_ref() {
            fires.push(Fire {
                pointer: true,
                kind: "pointermove",
                target: to,
                related: None,
            });
            fires.push(Fire {
                pointer: false,
                kind: "mousemove",
                target: to,
                related: None,
            });
        }
        self.fire_pointer_events(&fires, client, modifiers);
        true
    }

    fn fire_pointer_events(&mut self, fires: &[Fire], (x, y): (f32, f32), modifiers: u32) {
        let _entered = self.entered();
        v8::scope_with_context!(let scope, &mut self.isolate, &self.context);
        v8::tc_scope!(let scope, scope);
        let global = scope.get_current_context().global(scope);
        let Some(mouse) = global_fn(scope, global, "MouseEvent") else {
            return;
        };
        let pointer = global_fn(scope, global, "PointerEvent").unwrap_or(mouse);
        let (page_x, page_y) = (
            x as f64 + global_number(scope, global, "scrollX"),
            y as f64 + global_number(scope, global, "scrollY"),
        );
        for fire in fires {
            let boundary_only = fire.kind.ends_with("enter") || fire.kind.ends_with("leave");
            let init = v8::Object::new(scope);
            for (name, value) in [
                ("bubbles", !boundary_only),
                ("cancelable", !boundary_only),
                ("composed", !boundary_only),
                ("shiftKey", modifiers & 1 != 0),
                ("ctrlKey", modifiers & 2 != 0),
                ("altKey", modifiers & 4 != 0),
                ("metaKey", modifiers & 8 != 0),
            ] {
                let value = v8::Boolean::new(scope, value).into();
                set_prop(scope, init, name, value);
            }
            for (name, value) in [
                ("clientX", x as f64),
                ("clientY", y as f64),
                ("button", 0.0),
                ("buttons", 0.0),
            ] {
                let value = v8::Number::new(scope, value).into();
                set_prop(scope, init, name, value);
            }
            set_prop(scope, init, "view", global.into());
            if let Some(related) = fire.related {
                let related =
                    create_js_node(scope, related.clone(), &self.registry, &self.document);
                set_prop(scope, init, "relatedTarget", related.into());
            }
            let ctor = if fire.pointer { pointer } else { mouse };
            let kind = v8_str(scope, fire.kind);
            let Some(event) = ctor.new_instance(scope, &[kind.into(), init.into()]) else {
                continue;
            };
            let trusted = v8::Boolean::new(scope, true).into();
            set_prop(scope, event, "isTrusted", trusted);
            for (name, value) in [("pageX", page_x), ("pageY", page_y)] {
                let value = v8::Number::new(scope, value).into();
                set_prop(scope, event, name, value);
            }
            if fire.pointer {
                for (name, value) in [
                    ("pointerId", 1.0),
                    ("width", 1.0),
                    ("height", 1.0),
                    ("pressure", 0.0),
                ] {
                    let value = v8::Number::new(scope, value).into();
                    set_prop(scope, event, name, value);
                }
                let mouse_type = v8_str(scope, "mouse").into();
                set_prop(scope, event, "pointerType", mouse_type);
                let primary = v8::Boolean::new(scope, true).into();
                set_prop(scope, event, "isPrimary", primary);
            }
            let target = create_js_node(scope, fire.target.clone(), &self.registry, &self.document);
            let key = v8_str(scope, "dispatchEvent");
            let dispatch = target
                .get(scope, key.into())
                .and_then(|v| v8::Local::<v8::Function>::try_from(v).ok());
            if let Some(dispatch) = dispatch
                && dispatch
                    .call(scope, target.into(), &[event.into()])
                    .is_none()
            {
                log::warn!(target: "aurora::js", "{}: {}", fire.kind, exception_message(scope, "threw"));
            }
        }
        scope.perform_microtask_checkpoint();
    }
}
