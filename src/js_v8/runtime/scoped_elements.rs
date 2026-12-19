//! Per-node custom element registry selection. The document still owns the
//! construction stack and reaction queues, regardless of definition source.
use std::rc::Rc;

use crate::dom::{Node, NodePtr};
use crate::js_v8::bindings::DocumentTreeMembers;
use crate::js_v8::custom_elements::{self, CeDefinition, CeReactionsGuard, CeRegistry};
use crate::js_v8::dom_exception::throw_dom_exception;
use crate::js_v8::dom_impl::Dom;
use crate::js_v8::node_create::{self, create_js_node, this_interface};
use crate::js_v8::tree::mutation::is_connected_to;

use super::{NodeRegistry, ce_interface, ctx_registry};

#[derive(Clone)]
pub(in crate::js_v8) struct Selection {
    registry: Rc<CeRegistry>,
    object: v8::Global<v8::Object>,
}

fn selection(owner: &NodeRegistry, node: &NodePtr) -> Option<Option<Selection>> {
    let id = owner.node_id(node)?;
    owner.scoped_registries.borrow().get(&id).cloned()
}

pub(in crate::js_v8) fn is_global(owner: &NodeRegistry, node: &NodePtr) -> bool {
    selection(owner, node).is_none()
}

fn associated_registry(owner: &NodeRegistry, node: &NodePtr) -> Option<Rc<CeRegistry>> {
    match selection(owner, node) {
        None => Some(owner.ce_registry.clone()),
        Some(explicit) => explicit.map(|selected| selected.registry),
    }
}

pub(in crate::js_v8) fn definition(
    owner: &NodeRegistry,
    node: &NodePtr,
    tag: &str,
) -> Option<Rc<CeDefinition>> {
    associated_registry(owner, node)?.lookup(tag)
}

fn set_selection(owner: &NodeRegistry, node: &NodePtr, selected: Option<Selection>) {
    let id = owner.register(node.clone());
    if selected
        .as_ref()
        .is_some_and(|s| Rc::ptr_eq(&owner.ce_registry, &s.registry))
    {
        owner.scoped_registries.borrow_mut().remove(&id);
    } else {
        owner.scoped_registries.borrow_mut().insert(id, selected);
    }
}

pub(in crate::js_v8) fn set_from_value(
    scope: &mut v8::PinScope<'_, '_>,
    owner: &NodeRegistry,
    node: &NodePtr,
    value: v8::Local<v8::Value>,
) -> bool {
    if value.is_null() {
        set_selection(owner, node, None);
        return true;
    }
    if let Ok(object) = v8::Local::<v8::Object>::try_from(value)
        && let Some(registry) = ce_interface::resolve_registry(scope, object)
    {
        set_selection(
            owner,
            node,
            Some(Selection {
                registry,
                object: v8::Global::new(scope, object),
            }),
        );
        return true;
    }
    super::type_error(scope, "Expected a CustomElementRegistry");
    false
}

pub(super) fn is_global_for_node(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if let Some(owner) = ctx_registry(scope)
        && let Some(node) = node_create::node_from_js(scope, args.get(0), &owner)
    {
        retval.set_bool(is_global(&owner, &node));
    }
}

pub(super) fn create_with_registry(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(data) = this_interface(scope, &args, "Document") else {
        return;
    };
    let Some(name) = args.get(0).to_string(scope) else {
        return;
    };
    let Ok(node) = Dom::create_element(
        scope,
        &data.registry,
        &data.node,
        name.to_rust_string_lossy(scope),
    ) else {
        return;
    };
    if !set_from_value(scope, &data.registry, &node, args.get(1)) {
        return;
    }
    let wrapper = create_js_node(scope, node.clone(), &data.registry, &data.node);
    custom_elements::upgrade_element_now(scope, &data.registry, &node);
    retval.set(wrapper.into());
}

pub(in crate::js_v8) fn get_registry(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(data) = node_create::this_node(scope, &args) else {
        return;
    };
    let interface = node_create::interface_for(&data.node);
    if interface != "ShadowRoot"
        && !crate::js_v8::bindings::implements(interface, "Element")
        && !crate::js_v8::bindings::implements(interface, "Document")
    {
        return crate::js_v8::templates::throw_illegal_invocation(scope);
    }
    let object = match selection(&data.registry, &data.node) {
        None => ce_interface::window_instance(scope),
        Some(explicit) => explicit.map(|selected| selected.object),
    };
    if let Some(object) = object {
        retval.set(v8::Local::new(scope, object).into());
    } else {
        retval.set_null();
    }
}

fn elements(root: &NodePtr, shadow: bool) -> Vec<NodePtr> {
    let mut stack = vec![root.clone()];
    let mut result = Vec::new();
    while let Some(node) = stack.pop() {
        match &*node.borrow() {
            Node::Element(el) => {
                if el.tag_name != "#document-fragment" {
                    result.push(node.clone());
                }
                stack.extend(el.children.iter().rev().cloned());
                if shadow {
                    stack.extend(el.shadow_root.iter().cloned());
                }
            }
            Node::Document { children, .. } => stack.extend(children.iter().rev().cloned()),
            _ => {}
        }
    }
    result
}

pub(super) fn initialize(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    _: v8::ReturnValue,
) {
    let Some(registry) = ce_interface::registry(scope, &args) else {
        return;
    };
    let Some(owner) = ctx_registry(scope) else {
        return;
    };
    let Some(root) = node_create::node_from_js(scope, args.get(0), &owner) else {
        return super::type_error(scope, "initialize requires a Node");
    };
    if Rc::ptr_eq(&owner.ce_registry, &registry) && matches!(&*root.borrow(), Node::Document { .. })
    {
        throw_dom_exception(
            scope,
            "NotSupportedError",
            "The global registry cannot initialize a document",
        );
        return;
    }
    let selected = Selection {
        registry,
        object: v8::Global::new(scope, args.this()),
    };
    let guard = CeReactionsGuard::new(scope, &owner);
    if node_create::interface_for(&root) == "ShadowRoot"
        && matches!(selection(&owner, &root), Some(None))
    {
        set_selection(&owner, &root, Some(selected.clone()));
    }
    for node in elements(&root, false) {
        if matches!(selection(&owner, &node), Some(None)) {
            set_selection(&owner, &node, Some(selected.clone()));
        }
        queue_upgrade(&owner, &selected.registry, &node);
    }
    drop(guard);
}

pub(super) fn upgrade_tree(
    scope: &mut v8::PinScope<'_, '_>,
    owner: &Rc<NodeRegistry>,
    registry: &Rc<CeRegistry>,
    root: &NodePtr,
) {
    let _guard = CeReactionsGuard::new(scope, owner);
    for node in elements(root, true) {
        queue_upgrade(owner, registry, &node);
    }
}

pub(super) fn upgrade_defined(
    scope: &mut v8::PinScope<'_, '_>,
    owner: &Rc<NodeRegistry>,
    registry: &Rc<CeRegistry>,
    name: &str,
) {
    let Some(document) = owner.document.borrow().clone() else {
        return;
    };
    let _guard = CeReactionsGuard::new(scope, owner);
    for node in elements(&document, true) {
        if node
            .borrow()
            .as_element()
            .is_some_and(|el| el.tag_name == name)
        {
            queue_upgrade(owner, registry, &node);
        }
    }
}

fn queue_upgrade(owner: &Rc<NodeRegistry>, registry: &Rc<CeRegistry>, node: &NodePtr) {
    if associated_registry(owner, node).is_some_and(|assigned| Rc::ptr_eq(registry, &assigned)) {
        let connected = owner
            .document
            .borrow()
            .as_ref()
            .is_some_and(|document| is_connected_to(document, node));
        custom_elements::try_upgrade_element(owner, node, connected);
    }
}

/// Fragment parsing inherits its context node's registry.
pub(in crate::js_v8) fn inherit_for_fragment(
    owner: &NodeRegistry,
    context: &NodePtr,
    children: &[NodePtr],
) {
    if let Some(assignment) = selection(owner, context) {
        for child in children {
            for node in elements(child, false) {
                set_selection(owner, &node, assignment.clone());
            }
        }
    }
}
