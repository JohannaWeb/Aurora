//! `sheet` of the elements that can have a stylesheet:
//! <https://drafts.csswg.org/cssom/#the-linkstyle-interface>.

use std::rc::Rc;

use super::super::location::accessor;
use super::super::node_create::create_js_node;
use super::super::receiver::in_own_window;
use super::super::registry::NodeRegistry;
use super::super::templates::{node_handle, throw_illegal_invocation};
use super::super::tree::mutation::is_connected_to;
use super::place::{OWNER, SHEET, TEXT};
use super::{Args, Object, Scope, get, get_object, new_object, set, set_text};
use crate::blitz_document::SheetKey;
use crate::dom::NodePtr;

/// The stylesheet that an element was found to have last.
const FOUND: &str = "LinkStyle.sheet";
/// The text that the stylesheet of an element was made from, if the renderer
/// doesn't have the element.
const SOURCE: &str = "CSSStyleSheet.source";

pub(super) fn install_on<'s>(scope: Scope<'_, 's, '_>, prototype: Object<'s>) {
    let getter = in_own_window(sheet);
    accessor(scope, prototype, "sheet", getter, None, None, true);
}

fn sheet<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    let element = args.this();
    if node_handle(scope, element).is_none() {
        return throw_illegal_invocation(scope);
    }
    match sheet_of(scope, element) {
        Some(sheet) => rv.set(sheet.into()),
        None => rv.set_null(),
    }
}

pub(super) fn wrapper<'s>(
    scope: Scope<'_, 's, '_>,
    registry: &Rc<NodeRegistry>,
    node: NodePtr,
) -> Object<'s> {
    // Nothing is done with the document
    let document = node.clone();
    create_js_node(scope, node, registry, &document)
}

/// The stylesheet that an element has now, the same object for as long as the
/// element has it.
pub(super) fn sheet_of<'s>(scope: Scope<'_, 's, '_>, element: Object<'s>) -> Option<Object<'s>> {
    let data = node_handle(scope, element)?;
    let found = get_object(scope, element, FOUND);
    if let Some(document) = data.registry.render_document() {
        let version = document.try_borrow().ok()?.sheet_version(&data.node)?;
        if let Some(sheet) = found
            && get(scope, sheet, TEXT).is_none()
            && let Some(number) = get(scope, sheet, SHEET)?.number_value(scope)
        {
            let key = SheetKey::Element {
                owner: data.node.clone(),
                version: number as u64,
            };
            if document.try_borrow().ok()?.has_sheet(&key) {
                return Some(sheet);
            }
        }
        return new_sheet(scope, element, version as f64);
    }
    // Only the text of `<style>` is there without the renderer
    if !data.node.is_tag("style") || !is_connected_to(&data.document, &data.node) {
        return None;
    }
    let text = data
        .node
        .children()
        .iter()
        .fold(String::new(), |text, child| {
            text + &child.read_data(str::to_string).unwrap_or_default()
        });
    if let Some(sheet) = found
        && get(scope, sheet, SOURCE)?.to_rust_string_lossy(scope) == text
    {
        return Some(sheet);
    }
    let sheet = new_sheet(scope, element, -1.0)?;
    set_text(scope, sheet, SOURCE, &text);
    set_text(scope, sheet, TEXT, &text);
    Some(sheet)
}

fn new_sheet<'s>(scope: Scope<'_, 's, '_>, element: Object<'s>, number: f64) -> Option<Object<'s>> {
    let sheet = new_object(scope, "CSSStyleSheet")?;
    let number = v8::Number::new(scope, number).into();
    set(scope, sheet, SHEET, number);
    set(scope, sheet, OWNER, element.into());
    set(scope, element, FOUND, sheet.into());
    Some(sheet)
}
