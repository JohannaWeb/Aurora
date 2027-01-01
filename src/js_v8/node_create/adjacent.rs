use crate::dom::{Attributes, NodePtr};
use crate::js_v8::custom_elements::CeReactionsGuard;
use crate::js_v8::tree::mutation;

use super::NodeData;
use super::identity::{node_from_js, parent_of, parsed_html_nodes, sibling_of, this_node};

fn find_parent_for_node(node_data: &NodeData) -> Option<NodePtr> {
    parent_of(&node_data.node)
}

fn sibling_for_node(node_data: &NodeData, delta: i32, elements_only: bool) -> Option<NodePtr> {
    sibling_of(&node_data.node, delta, elements_only)
}

fn insert_nodes_at_position(
    scope: &mut v8::PinScope<'_, '_>,
    node_data: &NodeData,
    position: &str,
    nodes: Vec<NodePtr>,
) -> bool {
    match position.to_ascii_lowercase().as_str() {
        "beforebegin" => {
            let Some(parent) = find_parent_for_node(node_data) else {
                return false;
            };
            for node in nodes {
                let _mutation_result = mutation::apply_dom_mutation(
                    &node_data.registry,
                    mutation::DomMutation::InsertBefore {
                        parent: &parent,
                        new_child: &node,
                        ref_child: Some(&node_data.node),
                    },
                );
            }
            node_data.registry.mark_layout_dirty(&parent);
            true
        }
        "afterbegin" => {
            for node in nodes.into_iter().rev() {
                let _mutation_result = mutation::apply_dom_mutation(
                    &node_data.registry,
                    mutation::DomMutation::PrependChild {
                        parent: &node_data.node,
                        child: &node,
                    },
                );
            }
            node_data.registry.mark_layout_dirty(&node_data.node);
            true
        }
        "beforeend" => {
            for node in nodes {
                let _mutation_result = mutation::apply_dom_mutation(
                    &node_data.registry,
                    mutation::DomMutation::AppendChild {
                        parent: &node_data.node,
                        child: &node,
                    },
                );
            }
            node_data.registry.mark_layout_dirty(&node_data.node);
            true
        }
        "afterend" => {
            let Some(parent) = find_parent_for_node(node_data) else {
                return false;
            };
            let reference = sibling_for_node(node_data, 1, false);
            for node in nodes {
                let _mutation_result = mutation::apply_dom_mutation(
                    &node_data.registry,
                    mutation::DomMutation::InsertBefore {
                        parent: &parent,
                        new_child: &node,
                        ref_child: reference.as_ref(),
                    },
                );
            }
            node_data.registry.mark_layout_dirty(&parent);
            true
        }
        _ => {
            let _ = scope;
            false
        }
    }
}

pub(super) fn insert_adjacent_html(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let position = args.get(0).to_rust_string_lossy(scope);
    let html = args.get(1).to_rust_string_lossy(scope);
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);
    let context = match position.to_ascii_lowercase().as_str() {
        "beforebegin" | "afterend" => find_parent_for_node(&node_data),
        _ => Some(node_data.node.clone()),
    };
    let Some(mut context) = context else {
        return;
    };
    if context.is_tag("html") {
        context = context.new_html_element("body", Attributes::default());
    }
    let nodes = parsed_html_nodes(&context, &html);
    insert_nodes_at_position(scope, &node_data, &position, nodes);
}

pub(super) fn insert_adjacent_text(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let position = args.get(0).to_rust_string_lossy(scope);
    let text = args.get(1).to_rust_string_lossy(scope);
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);
    insert_nodes_at_position(
        scope,
        &node_data,
        &position,
        vec![node_data.node.new_text(text)],
    );
}

pub(super) fn insert_adjacent_element(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let position = args.get(0).to_rust_string_lossy(scope);
    let element_value = args.get(1);
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    let _reactions = CeReactionsGuard::new(scope, &node_data.registry);
    let Some(element) = node_from_js(scope, element_value, &node_data.registry) else {
        retval.set(v8::null(scope).into());
        return;
    };
    if insert_nodes_at_position(scope, &node_data, &position, vec![element]) {
        retval.set(element_value);
    } else {
        retval.set(v8::null(scope).into());
    }
}
