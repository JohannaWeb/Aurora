//! Finding nodes by id, tag, class and parent.

use crate::dom::NodePtr;

pub(crate) fn find_by_id(node: &NodePtr, id: &str) -> Option<NodePtr> {
    node.subtree().find(|node| {
        node.read_attributes(|it| it.get("id").is_some_and(|it| it == id)) == Some(true)
    })
}

pub(crate) fn collect_by_tag(node: &NodePtr, tag: &str, out: &mut Vec<NodePtr>) {
    let matches = |name: &str| tag == "*" || name.eq_ignore_ascii_case(tag);
    out.extend(
        node.subtree()
            .filter(|node| node.read_tag_name(matches) == Some(true)),
    );
}

#[allow(dead_code)]
pub(crate) fn collect_by_class(node: &NodePtr, class: &str, out: &mut Vec<NodePtr>) {
    let has_class = |node: &NodePtr| {
        let classes = node.attribute("class").unwrap_or_default();
        classes.split_whitespace().any(|it| it == class)
    };
    out.extend(node.subtree().filter(has_class));
}

pub(crate) fn find_parent(root: &NodePtr, target: &NodePtr) -> Option<NodePtr> {
    // The parent back-pointer is authoritative: the runtime links the initial
    // tree and the mutation primitives maintain it, so `None` means `target` has
    // no parent (e.g. a freshly created, not-yet-attached node) and we must NOT
    // fall back to an O(N) document scan — that scan, run per `isConnected`
    // check on detached nodes during boot, was the quadratic hot spot.
    let parent = target.parent()?;
    if is_direct_child(&parent, target) {
        return Some(parent);
    }
    // A shadow root (and a template's content fragment) is retained on its host
    // via a dedicated field — `el.shadow_root` / `el.template_contents` — and is
    // intentionally absent from the light `children` list. Its back-pointer is
    // still authoritative; treating it as "stale" here would `clear_parent` the
    // host link that connectivity (`isConnected`) and the `.host` accessor rely
    // on. Honor it without scanning.
    if is_retained_subtree_root(&parent, target) {
        return Some(parent);
    }
    // Safety net: the pointer is set but no longer lists `target` (a move that
    // missed a maintenance site). Scan once and repair so we self-correct.
    let found = find_parent_scan(root, target);
    match &found {
        Some(parent) => crate::dom::set_parent(target, parent),
        None => crate::dom::clear_parent(target),
    }
    found
}

/// True when `target` is `parent`'s shadow root or template content fragment —
/// retained via a dedicated field rather than the light `children` list, but a
/// legitimate (non-stale) parent relationship.
fn is_retained_subtree_root(parent: &NodePtr, target: &NodePtr) -> bool {
    parent.shadow_root().as_ref() == Some(target)
        || parent.template_contents().as_ref() == Some(target)
        || (target.is_fragment() && parent.is_tag("template"))
}

fn is_direct_child(parent: &NodePtr, target: &NodePtr) -> bool {
    parent.read_children(|children| children.contains(target))
}

fn find_parent_scan(root: &NodePtr, target: &NodePtr) -> Option<NodePtr> {
    let mut roots = vec![root.clone()];
    while let Some(root) = roots.pop() {
        for node in root.subtree() {
            let contents = node.template_contents();
            if is_direct_child(&node, target) || contents.as_ref() == Some(target) {
                return Some(node);
            }
            roots.extend(contents);
        }
    }
    None
}
