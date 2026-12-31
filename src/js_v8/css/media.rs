//! `MediaList`, the media of a stylesheet or rule:
//! <https://drafts.csswg.org/cssom/#the-medialist-interface>.

use super::super::dom_exception::throw_dom_exception;
use super::super::location::accessor;
use super::super::navigator::interface::operation;
use super::super::node_create::v8_str;
use super::super::receiver::in_own_window;
use super::super::templates::throw_illegal_invocation;
use super::place::{self, Place};
use super::{
    Args, Object, Scope, define, get, get_object, lists, new_object, rules, set, text_argument,
};

/// The stylesheet or rule that a list has the media of.
const OF: &str = "MediaList.of";
/// The list of a stylesheet or rule.
const MEDIA: &str = "CSS.media";

pub(super) fn install(scope: Scope) {
    let shape = |instance: v8::Local<v8::ObjectTemplate>| {
        instance.set_indexed_property_handler(lists::indexed());
    };
    let Some((_, prototype)) = define(scope, "MediaList", None, shape) else {
        return;
    };
    let getter = in_own_window(media_text);
    let setter = Some(in_own_window(set_media_text));
    accessor(scope, prototype, "mediaText", getter, setter, None, true);
    lists::install_members(scope, prototype);
    operation(scope, prototype, "appendMedium", 1, append, None);
    operation(scope, prototype, "deleteMedium", 1, delete, None);
    operation(scope, prototype, "toString", 0, media_text, None);
}

/// Defines the attribute `media` of a stylesheet or rule.
pub(super) fn install_on<'s>(scope: Scope<'_, 's, '_>, prototype: Object<'s>) {
    let getter = in_own_window(media);
    let setter = Some(in_own_window(set_media));
    accessor(scope, prototype, "media", getter, setter, None, true);
}

fn media<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    match media_of(scope, args.this()) {
        Some(list) => rv.set(list.into()),
        None => throw_illegal_invocation(scope),
    }
}

fn media_of<'s>(scope: Scope<'_, 's, '_>, object: Object<'s>) -> Option<Object<'s>> {
    if get(scope, object, place::SHEET).is_none() && get(scope, object, place::RULE).is_none() {
        return None;
    }
    if let Some(list) = get_object(scope, object, MEDIA) {
        return Some(list);
    }
    let list = new_object(scope, "MediaList")?;
    set(scope, list, OF, object.into());
    set(scope, object, MEDIA, list.into());
    Some(list)
}

/// `[PutForwards=mediaText]`
fn set_media<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    let Some(list) = media_of(scope, args.this()) else {
        return throw_illegal_invocation(scope);
    };
    if let Some(text) = args.get(0).to_string(scope) {
        let text = text.to_rust_string_lossy(scope);
        write(scope, list, &text);
    }
}

/// The media queries in a list; `None` if `list` is none.
pub(super) fn queries<'s>(scope: Scope<'_, 's, '_>, list: Object<'s>) -> Option<Vec<String>> {
    let of = get_object(scope, list, OF)?;
    let place = Place::of_parent(scope, of);
    let text = if get(scope, of, place::SHEET).is_some() {
        place.and_then(|place| place.read(scope, |document, id, _| document.stylesheet_media(id)))
    } else {
        let info = place.and_then(|place| place.info(scope));
        let mut attributes = info.into_iter().flat_map(|info| info.attributes);
        attributes
            .find(|(name, _)| matches!(*name, "conditionText" | "media"))
            .map(|(_, text)| text)
    };
    let text = text.unwrap_or_default();
    let queries = text.split(',').map(|query| query.trim().to_owned());
    Some(queries.filter(|query| !query.is_empty()).collect())
}

fn write<'s>(scope: Scope<'_, 's, '_>, list: Object<'s>, text: &str) {
    let Some(of) = get_object(scope, list, OF) else {
        return;
    };
    let Some(place) = Place::of_parent(scope, of) else {
        return;
    };
    // Text that can't be parsed is `not all`, so there is nothing to throw
    if get(scope, of, place::SHEET).is_some() {
        let _ = place.change(scope, |document, id, _| {
            document.update_stylesheet_media(id, text);
            Ok(())
        });
        return;
    }
    let _ = rules::replace(scope, &place, |old| {
        let body = old.starts_with("@media").then(|| old.find('{'))??;
        Some(format!("@media {text} {}", &old[body..]))
    });
}

/// `this` and its media queries; throws if it isn't a list of them.
fn receiver<'s>(scope: Scope<'_, 's, '_>, args: &Args<'s>) -> Option<Vec<String>> {
    let queries = queries(scope, args.this());
    if queries.is_none() {
        throw_illegal_invocation(scope);
    }
    queries
}

fn media_text<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, mut rv: v8::ReturnValue) {
    if let Some(queries) = receiver(scope, &args) {
        rv.set(v8_str(scope, &queries.join(", ")).into());
    }
}

fn set_media_text<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    if receiver(scope, &args).is_none() {
        return;
    }
    // [LegacyNullToEmptyString]
    let text = if args.get(0).is_null() {
        String::new()
    } else {
        let Some(text) = args.get(0).to_string(scope) else {
            return;
        };
        text.to_rust_string_lossy(scope)
    };
    write(scope, args.this(), &text);
}

fn append<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    let Some(mut queries) = receiver(scope, &args) else {
        return;
    };
    let Some(query) = text_argument(scope, &args, 0, "'appendMedium' on 'MediaList'") else {
        return;
    };
    if !queries.iter().any(|old| old.eq_ignore_ascii_case(&query)) {
        queries.push(query);
        write(scope, args.this(), &queries.join(", "));
    }
}

fn delete<'s>(scope: Scope<'_, 's, '_>, args: Args<'s>, _: v8::ReturnValue) {
    let Some(mut queries) = receiver(scope, &args) else {
        return;
    };
    let Some(query) = text_argument(scope, &args, 0, "'deleteMedium' on 'MediaList'") else {
        return;
    };
    let before = queries.len();
    queries.retain(|old| !old.eq_ignore_ascii_case(query.trim()));
    if queries.len() == before {
        let message = "Failed to execute 'deleteMedium' on 'MediaList': It isn't in the list.";
        return throw_dom_exception(scope, "NotFoundError", message);
    }
    write(scope, args.this(), &queries.join(", "));
}
