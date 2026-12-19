//! `DOMTokenList`s: an element's `classList` and an iframe's `sandbox`,
//! each a view of one attribute's whitespace-separated tokens.

use crate::dom::{Node, NodePtr};
use crate::js_v8::node_create::{NodeData, this_node, v8_str};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::templates::{self, TemplateKind};
use crate::js_v8::tree::mutation::{self, DomMutation};
use std::collections::BTreeSet;
use std::rc::Rc;

/// <https://html.spec.whatwg.org/multipage/iframe-embed-object.html#attr-iframe-sandbox>:
/// the keywords `sandbox` supports.
const SANDBOX_TOKENS: [&str; 13] = [
    "allow-downloads",
    "allow-forms",
    "allow-modals",
    "allow-orientation-lock",
    "allow-pointer-lock",
    "allow-popups",
    "allow-popups-to-escape-sandbox",
    "allow-presentation",
    "allow-same-origin",
    "allow-scripts",
    "allow-top-navigation",
    "allow-top-navigation-by-user-activation",
    "allow-top-navigation-to-custom-protocols",
];

pub(crate) fn build_classlist_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    node_data: &NodeData,
) -> v8::Local<'s, v8::Object> {
    build_token_list(scope, node_data, "class")
}

/// The token list for `node`'s `attribute` (`class` or `sandbox`).
pub(crate) fn build_token_list<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    node_data: &NodeData,
    attribute: &'static str,
) -> v8::Local<'s, v8::Object> {
    let kind = match attribute {
        "sandbox" => TemplateKind::SandboxList,
        _ => TemplateKind::ClassList,
    };
    let template = templates::cached(scope, &node_data.registry, kind, |scope, template| {
        let methods: [(&str, v8::FunctionCallback); 8] = {
            use v8::MapFnTo;
            [
                ("add", add.map_fn_to()),
                ("remove", remove.map_fn_to()),
                ("contains", contains.map_fn_to()),
                ("toggle", toggle.map_fn_to()),
                ("replace", replace.map_fn_to()),
                ("item", item.map_fn_to()),
                ("supports", supports.map_fn_to()),
                ("toString", to_string.map_fn_to()),
            ]
        };
        for (name, callback) in methods {
            install_method(scope, template, name, callback, attribute);
        }
    });
    let node_id = node_data.registry.register(node_data.node.clone());
    let obj = templates::instantiate_node(scope, template, node_id);
    let global = scope.get_current_context().global(scope);
    let ctor = global
        .get(scope, v8_str(scope, "DOMTokenList").into())
        .and_then(|value| value.to_object(scope));
    if let Some(proto) = ctor.and_then(|ctor| ctor.get(scope, v8_str(scope, "prototype").into())) {
        let _ = obj.set_prototype(scope, proto);
    }
    // Some YouTube bundles/polyfills replace DOMTokenList's prototype after
    // Aurora's bootstrap. Set the iterator on the snapshot itself as well, so
    // every fresh native `classList` result remains iterable regardless of
    // those later prototype changes.
    if let Some(symbol_ctor) = global
        .get(scope, v8_str(scope, "Symbol").into())
        .and_then(|value| value.to_object(scope))
        && let Some(iterator_key) = symbol_ctor
            .get(scope, v8_str(scope, "iterator").into())
            .and_then(|value| v8::Local::<v8::Symbol>::try_from(value).ok())
        && let Some(array_ctor) = global
            .get(scope, v8_str(scope, "Array").into())
            .and_then(|value| value.to_object(scope))
        && let Some(array_proto) = array_ctor
            .get(scope, v8_str(scope, "prototype").into())
            .and_then(|value| value.to_object(scope))
        && let Some(iterator) = array_proto.get(scope, iterator_key.into())
    {
        let _ = obj.set(scope, iterator_key.into(), iterator);
    }

    // Array-like shape (length + indexed tokens) so iteration helpers work.
    // The classList object is rebuilt on every `.classList` access, so a
    // snapshot taken here stays consistent with the live class attribute.
    let tokens: Vec<String> = match &*node_data.node.borrow() {
        Node::Element(el) => el
            .attributes
            .get(attribute)
            .map(|v| v.split_whitespace().map(String::from).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let length_key = v8_str(scope, "length");
    let length_val = v8::Integer::new(scope, tokens.len() as i32);
    obj.set(scope, length_key.into(), length_val.into());
    let value_key = v8_str(scope, "value");
    let value_val = v8_str(scope, &tokens.join(" "));
    obj.set(scope, value_key.into(), value_val.into());
    for (i, token) in tokens.iter().enumerate() {
        let token_val = v8_str(scope, token);
        obj.set_index(scope, i as u32, token_val.into());
    }

    obj
}

/// Installs a method that receives the list's attribute name as its data.
fn install_method<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    template: v8::Local<v8::ObjectTemplate>,
    name: &str,
    callback: v8::FunctionCallback,
    attribute: &str,
) {
    let t = v8::FunctionTemplate::builder_raw(callback)
        .data(v8_str(scope, attribute).into())
        .build(scope);
    let name_str = v8_str(scope, name);
    template.set(name_str.into(), t.into());
}

fn add(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    if args.length() == 0 {
        return;
    }

    let tokens: Vec<String> = (0..args.length())
        .map(|i| args.get(i).to_rust_string_lossy(scope))
        .collect();
    modify_classlist(
        &node_data.registry,
        &node_data.node,
        &attribute(scope, &args),
        |set| {
            for cls in tokens {
                set.insert(cls);
            }
            true
        },
    );
}

fn remove(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut _retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };
    if args.length() == 0 {
        return;
    }

    let tokens: Vec<String> = (0..args.length())
        .map(|i| args.get(i).to_rust_string_lossy(scope))
        .collect();
    modify_classlist(
        &node_data.registry,
        &node_data.node,
        &attribute(scope, &args),
        |set| {
            let mut changed = false;
            for cls in &tokens {
                if set.remove(cls) {
                    changed = true;
                }
            }
            changed
        },
    );
}

fn contains(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let cls = args.get(0).to_rust_string_lossy(scope);
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };

    let b = node_data.node.borrow();
    if let Node::Element(el) = &*b
        && let Some(v) = el.attributes.get(&attribute(scope, &args))
    {
        let present = v.split_whitespace().any(|c| c == cls);
        retval.set(v8::Boolean::new(scope, present).into());
        return;
    }
    retval.set(v8::Boolean::new(scope, false).into());
}

fn toggle(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let cls = args.get(0).to_rust_string_lossy(scope);
    let force = (args.length() > 1 && !args.get(1).is_undefined())
        .then(|| args.get(1).boolean_value(scope));
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };

    let mut present = false;
    modify_classlist(
        &node_data.registry,
        &node_data.node,
        &attribute(scope, &args),
        |set| {
            let already = set.contains(&cls);
            match force {
                Some(true) => {
                    present = true;
                    set.insert(cls)
                }
                Some(false) => {
                    present = false;
                    set.remove(&cls)
                }
                None => {
                    if already {
                        set.remove(&cls);
                        present = false;
                    } else {
                        set.insert(cls);
                        present = true;
                    }
                    true
                }
            }
        },
    );
    retval.set(v8::Boolean::new(scope, present).into());
}

fn replace(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let old_cls = args.get(0).to_rust_string_lossy(scope);
    let new_cls = args.get(1).to_rust_string_lossy(scope);
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };

    let mut swapped = false;
    modify_classlist(
        &node_data.registry,
        &node_data.node,
        &attribute(scope, &args),
        |set| {
            if set.remove(&old_cls) {
                set.insert(new_cls);
                swapped = true;
            }
            swapped
        },
    );
    retval.set(v8::Boolean::new(scope, swapped).into());
}

fn item(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let idx = args.get(0).uint32_value(scope).unwrap_or(0) as usize;
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };

    let b = node_data.node.borrow();
    if let Node::Element(el) = &*b
        && let Some(v) = el.attributes.get(&attribute(scope, &args))
        && let Some(cls) = v.split_whitespace().nth(idx)
    {
        let s = v8_str(scope, cls);
        retval.set(s.into());
        return;
    }
    retval.set(v8::null(scope).into());
}

fn to_string(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let Some(node_data) = this_node(scope, &args) else {
        return;
    };

    let b = node_data.node.borrow();
    if let Node::Element(el) = &*b
        && let Some(v) = el.attributes.get(&attribute(scope, &args))
    {
        let s = v8_str(scope, v);
        retval.set(s.into());
        return;
    }
    let empty = v8_str(scope, "");
    retval.set(empty.into());
}

fn modify_classlist<F: FnOnce(&mut BTreeSet<String>) -> bool>(
    registry: &Rc<NodeRegistry>,
    node: &NodePtr,
    attribute: &str,
    f: F,
) {
    let (had_class, mut set) = match &*node.borrow() {
        Node::Element(el) => match el.attributes.get(attribute) {
            Some(s) => (
                true,
                s.split_whitespace()
                    .map(String::from)
                    .collect::<BTreeSet<_>>(),
            ),
            None => (false, BTreeSet::new()),
        },
        _ => return,
    };
    if !f(&mut set) {
        return;
    }
    let joined = set.into_iter().collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        if had_class {
            mutation::apply_dom_mutation(
                registry,
                DomMutation::RemoveAttribute {
                    node,
                    name: attribute,
                },
            );
        }
    } else {
        mutation::apply_dom_mutation(
            registry,
            DomMutation::SetAttribute {
                node,
                name: attribute,
                value: &joined,
            },
        );
    }
}

/// The attribute a list method's token list views.
fn attribute(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments) -> String {
    args.data().to_rust_string_lossy(scope)
}

/// <https://dom.spec.whatwg.org/#dom-domtokenlist-supports>
fn supports(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    if this_node(scope, &args).is_none() {
        return;
    }
    if attribute(scope, &args) != "sandbox" {
        let message = v8_str(
            scope,
            "Failed to execute 'supports' on 'DOMTokenList': DOMTokenList has no supported tokens.",
        );
        let exception = v8::Exception::type_error(scope, message);
        scope.throw_exception(exception);
        return;
    }
    let token = args.get(0).to_rust_string_lossy(scope).to_ascii_lowercase();
    let supported = SANDBOX_TOKENS.contains(&token.as_str());
    retval.set(v8::Boolean::new(scope, supported).into());
}
