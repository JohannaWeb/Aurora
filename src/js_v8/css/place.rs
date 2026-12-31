//! Where the rules of an object are in the renderer.

use std::cell::RefCell;
use std::rc::Rc;

use blitz_dom::{BaseDocument, CssRuleInfo, CssomError, StylesheetId};

use super::super::node_create::v8_str;
use super::super::registry::NodeRegistry;
use super::super::templates::node_handle;
use super::{Object, Scope, forget, get, get_object, new_object, set, set_text};
use crate::blitz_document::{BlitzDocument, SheetKey};

/// Every stylesheet has it: the number that the renderer knows it by.
pub(super) const SHEET: &str = "CSSStyleSheet.sheet";
/// The element that has the stylesheet, or `null`.
pub(super) const OWNER: &str = "CSSStyleSheet.owner";
/// The text of a stylesheet or rule that the renderer doesn't have (any more).
pub(super) const TEXT: &str = "CSS.text";

/// Every rule has it.
pub(super) const RULE: &str = "CSSRule";
/// The list that a rule is in.
const LIST: &str = "CSSRule.list";
/// Where in the list it was found last.
const INDEX: &str = "CSSRule.index";
/// The list of the rules in a stylesheet or rule, once script asked for it.
const CHILDREN: &str = "CSS.rules";

/// The stylesheet or rule that a list has the rules of.
pub(super) const PARENT: &str = "CSSRuleList.parent";
/// The objects of a list's rules, those of them that script asked for.
const RULES: &str = "CSSRuleList.rules";

/// The place of a rule, or of a list of rules, in a stylesheet.
pub(super) struct Place<'s> {
    root: Root<'s>,
    /// The index of the rule in each of the lists that it is in.
    path: Vec<usize>,
}

enum Root<'s> {
    Sheet(SheetKey),
    /// Only this object has it, as [`TEXT`].
    Text(Object<'s>),
}

/// The document that the current window's stylesheets are in.
pub(super) fn document(scope: Scope) -> Option<Rc<RefCell<BlitzDocument>>> {
    let registry = scope.get_current_context().get_slot::<NodeRegistry>()?;
    registry.style_document()
}

impl<'s> Place<'s> {
    /// That of all the rules of a stylesheet.
    pub(super) fn of_sheet(scope: Scope<'_, 's, '_>, sheet: Object<'s>) -> Option<Self> {
        let path = Vec::new();
        let number = get(scope, sheet, SHEET)?.number_value(scope)?;
        if get(scope, sheet, TEXT).is_some() {
            let root = Root::Text(sheet);
            return Some(Self { root, path });
        }
        let Some(owner) = get_object(scope, sheet, OWNER) else {
            let root = Root::Sheet(SheetKey::Constructed(number as u64));
            return Some(Self { root, path });
        };
        let key = SheetKey::Element {
            owner: node_handle(scope, owner)?.node,
            version: number as u64,
        };
        if document(scope)?.try_borrow().ok()?.has_sheet(&key) {
            let root = Root::Sheet(key);
            return Some(Self { root, path });
        }
        // The element has another one now, or none. This one lives on, but
        // the rules that it had are gone.
        let null = v8::null(scope).into();
        set(scope, sheet, OWNER, null);
        set_text(scope, sheet, TEXT, "");
        reset_children(scope, sheet);
        let root = Root::Text(sheet);
        Some(Self { root, path })
    }

    /// That of a rule; `None` if there is no such rule any more.
    pub(super) fn of_rule(scope: Scope<'_, 's, '_>, rule: Object<'s>) -> Option<Self> {
        if get(scope, rule, TEXT).is_some() {
            return Some(Self {
                root: Root::Text(rule),
                path: vec![0],
            });
        }
        let list = get_object(scope, rule, LIST)?;
        let index = index_in(scope, list, rule)?;
        let mut place = Self::of_list(scope, list)?;
        place.path.push(index as usize);
        Some(place)
    }

    pub(super) fn of_list(scope: Scope<'_, 's, '_>, list: Object<'s>) -> Option<Self> {
        let parent = get_object(scope, list, PARENT)?;
        Self::of_parent(scope, parent)
    }

    /// That of the rules in a stylesheet or rule.
    pub(super) fn of_parent(scope: Scope<'_, 's, '_>, parent: Object<'s>) -> Option<Self> {
        if get(scope, parent, SHEET).is_some() {
            Self::of_sheet(scope, parent)
        } else {
            Self::of_rule(scope, parent)
        }
    }

    /// `read` in the stylesheet, with the path to the place.
    pub(super) fn read<R>(
        &self,
        scope: Scope<'_, 's, '_>,
        read: impl FnOnce(&BaseDocument, StylesheetId, &[usize]) -> Option<R>,
    ) -> Option<R> {
        let document = document(scope)?;
        let mut document = document.try_borrow_mut().ok()?;
        let key = self.key(scope, &mut document);
        document.read_sheet(&key, |document, id| read(document, id, &self.path))
    }

    /// Changes something in the stylesheet.
    pub(super) fn change<R>(
        &self,
        scope: Scope<'_, 's, '_>,
        change: impl FnOnce(&mut BaseDocument, StylesheetId, &[usize]) -> Result<R, CssomError>,
    ) -> Result<R, CssomError> {
        let document = document(scope).ok_or(CssomError::InvalidState)?;
        let mut document = document
            .try_borrow_mut()
            .map_err(|_| CssomError::InvalidState)?;
        let key = self.key(scope, &mut document);
        let changed = document.change_sheet(&key, |doc, id| change(doc, id, &self.path))?;
        if let Root::Text(holder) = self.root {
            let text = document.changed_scratch();
            set_text(scope, holder, TEXT, &text);
        } else {
            styles_changed(scope);
        }
        Ok(changed)
    }

    fn key(&self, scope: Scope<'_, 's, '_>, document: &mut BlitzDocument) -> SheetKey {
        match &self.root {
            Root::Sheet(key) => key.clone(),
            Root::Text(holder) => {
                let text = get(scope, *holder, TEXT)
                    .map(|text| text.to_rust_string_lossy(scope))
                    .unwrap_or_default();
                document.scratch_sheet(&text)
            }
        }
    }

    pub(super) fn info(&self, scope: Scope<'_, 's, '_>) -> Option<CssRuleInfo> {
        self.read(scope, BaseDocument::stylesheet_rule_info)
    }

    fn count(&self, scope: Scope<'_, 's, '_>) -> usize {
        self.read(scope, BaseDocument::stylesheet_rule_count)
            .unwrap_or(0)
    }
}

/// Has the page drawn again with the styles that it has now.
pub(super) fn styles_changed(scope: Scope) {
    let context = scope.get_current_context();
    if let Some(registry) = context.get_slot::<NodeRegistry>()
        && let Some(document) = &*registry.document.borrow()
    {
        registry.mark_style_dirty(document);
    }
}

fn rules_of<'s>(scope: Scope<'_, 's, '_>, list: Object<'s>) -> Option<v8::Local<'s, v8::Array>> {
    v8::Local::try_from(get(scope, list, RULES)?).ok()
}

fn index_in<'s>(scope: Scope<'_, 's, '_>, list: Object<'s>, rule: Object<'s>) -> Option<u32> {
    let rules = rules_of(scope, list)?;
    let is_at = |scope: Scope, index| rules.get_index(scope, index) == Some(rule.into());
    if let Some(index) = get(scope, rule, INDEX)
        && let Some(index) = index.uint32_value(scope)
        && index < rules.length()
        && is_at(scope, index)
    {
        return Some(index);
    }
    let index = (0..rules.length()).find(|index| is_at(scope, *index))?;
    set_index(scope, rule, index);
    Some(index)
}

fn set_index(scope: Scope, rule: v8::Local<v8::Object>, index: u32) {
    let index = v8::Integer::new_from_unsigned(scope, index).into();
    set(scope, rule, INDEX, index);
}

/// How many rules a list has.
pub(super) fn length<'s>(scope: Scope<'_, 's, '_>, list: Object<'s>) -> u32 {
    // This notices if the stylesheet is gone
    let place = Place::of_list(scope, list);
    let rules = rules_of(scope, list).map_or(0, |rules| rules.length());
    if place.is_some() { rules } else { 0 }
}

/// The rule at `index` of a list, the same object each time.
pub(super) fn rule_at<'s>(
    scope: Scope<'_, 's, '_>,
    list: Object<'s>,
    index: u32,
) -> Option<Object<'s>> {
    if index >= length(scope, list) {
        return None;
    }
    let rules = rules_of(scope, list)?;
    if let Some(rule) = rules.get_index(scope, index)
        && let Ok(rule) = v8::Local::<v8::Object>::try_from(rule)
    {
        return Some(rule);
    }
    let mut place = Place::of_list(scope, list)?;
    place.path.push(index as usize);
    let interface = place.info(scope)?.interface;
    let rule = new_object(scope, interface).or_else(|| new_object(scope, "CSSRule"))?;
    let marked = v8::Boolean::new(scope, true).into();
    set(scope, rule, RULE, marked);
    set(scope, rule, LIST, list.into());
    set_index(scope, rule, index);
    rules.set_index(scope, index, rule.into());
    Some(rule)
}

/// The list of the rules in a stylesheet or rule, the same object each time.
pub(super) fn children<'s>(scope: Scope<'_, 's, '_>, parent: Object<'s>) -> Option<Object<'s>> {
    let place = Place::of_parent(scope, parent)?;
    if let Some(list) = get_object(scope, parent, CHILDREN) {
        return Some(list);
    }
    let list = new_object(scope, "CSSRuleList")?;
    let count = place.count(scope);
    let rules = v8::Array::new(scope, count as i32);
    set(scope, list, PARENT, parent.into());
    set(scope, list, RULES, rules.into());
    set(scope, parent, CHILDREN, list.into());
    Some(list)
}

/// All rules in `parent` were replaced.
pub(super) fn reset_children<'s>(scope: Scope<'_, 's, '_>, parent: Object<'s>) {
    let Some(list) = get_object(scope, parent, CHILDREN) else {
        return;
    };
    let count = Place::of_parent(scope, parent).map_or(0, |place| place.count(scope));
    let rules = v8::Array::new(scope, count as i32).into();
    set(scope, list, RULES, rules);
}

/// Inserts a rule in a stylesheet or rule, and returns where it is.
pub(super) fn insert<'s>(
    scope: Scope<'_, 's, '_>,
    parent: Object<'s>,
    text: &str,
    index: usize,
) -> Result<u32, CssomError> {
    let place = Place::of_parent(scope, parent).ok_or(CssomError::NotFound)?;
    let index = place.change(scope, |document, id, path| {
        document.stylesheet_insert_rule(id, path, text, index)
    })? as u32;
    if let Some(list) = get_object(scope, parent, CHILDREN)
        && let Some(rules) = rules_of(scope, list)
    {
        let undefined = v8::undefined(scope).into();
        for index in (index..rules.length()).rev() {
            let rule = rules.get_index(scope, index).unwrap_or(undefined);
            rules.set_index(scope, index + 1, rule);
        }
        rules.set_index(scope, index, undefined);
    }
    Ok(index)
}

/// Deletes a rule of a stylesheet or rule.
pub(super) fn delete<'s>(
    scope: Scope<'_, 's, '_>,
    parent: Object<'s>,
    index: u32,
) -> Result<(), CssomError> {
    let place = Place::of_parent(scope, parent).ok_or(CssomError::NotFound)?;
    let rules = get_object(scope, parent, CHILDREN).and_then(|list| rules_of(scope, list));
    // Script keeps the rule if it has its object
    let kept = rules
        .and_then(|rules| rules.get_index(scope, index))
        .and_then(|rule| v8::Local::<v8::Object>::try_from(rule).ok())
        .and_then(|rule| Some((rule, Place::of_rule(scope, rule)?.info(scope)?.css_text)));
    place.change(scope, |document, id, path| {
        document.stylesheet_delete_rule(id, path, index as usize)
    })?;
    if let Some((rule, text)) = kept {
        set_text(scope, rule, TEXT, &text);
        forget(scope, rule, LIST);
    }
    let Some(rules) = rules else {
        return Ok(());
    };
    let last = rules.length().saturating_sub(1);
    for index in index..last {
        if let Some(rule) = rules.get_index(scope, index + 1) {
            rules.set_index(scope, index, rule);
        }
    }
    let length = v8::Integer::new_from_unsigned(scope, last).into();
    rules.set(scope, v8_str(scope, "length").into(), length);
    Ok(())
}

/// The stylesheet or rule that a rule is in, if it is still in one.
pub(super) fn parent_of<'s>(scope: Scope<'_, 's, '_>, rule: Object<'s>) -> Option<Object<'s>> {
    let list = get_object(scope, rule, LIST)?;
    index_in(scope, list, rule)?;
    get_object(scope, list, PARENT)
}
