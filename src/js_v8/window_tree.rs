//! Window members that say where a window is: `window`, `self`, `frames`,
//! `document`, `parent`, `top`, `frameElement` and `closed`:
//! <https://html.spec.whatwg.org/multipage/nav-history-apis.html#accessing-other-browsing-contexts>.
//!
//! `window`, `document` and `top` are [LegacyUnforgeable]: script can neither
//! replace nor delete them. The first two, and `self`, are plain values
//! rather than accessors: scripts read them all the time, and a call into
//! Rust takes over a hundred times as long.

use std::rc::Rc;

use super::node_create::v8_str;
use super::registry::NodeRegistry;
use super::window_members::{getter, readonly, replaceable_getter};

/// Where the current context's window is; a top-level window has none.
pub(super) struct Place {
    parent: v8::Global<v8::Object>,
    top: v8::Global<v8::Object>,
    /// The frame's element, unless its document may not see it.
    element: Option<v8::Global<v8::Object>>,
}

impl Place {
    /// The place of a frame in the window of the current context.
    pub(super) fn in_current(
        scope: &mut v8::PinScope<'_, '_>,
        element: Option<v8::Local<v8::Object>>,
    ) -> Rc<Self> {
        let context = scope.get_current_context();
        let parent = context.global(scope);
        Rc::new(Self {
            parent: v8::Global::new(scope, parent),
            top: match context.get_slot::<Self>() {
                Some(place) => place.top.clone(),
                None => v8::Global::new(scope, parent),
            },
            element: element.map(|element| v8::Global::new(scope, element)),
        })
    }
}

/// Installs the members on the current context's global object, once its
/// `document` is there.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<v8::Object>) {
    let key = v8_str(scope, "document");
    let document = global.get(scope, key.into());
    for (name, value) in [("window", Some(global.into())), ("document", document)] {
        let key = v8_str(scope, name);
        let locked = v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_DELETE;
        if let Some(value) = value {
            global.define_own_property(scope, key.into(), value, locked);
        }
    }
    let getter = getter(scope, "top", top, None);
    let undefined = v8::undefined(scope).into();
    let mut descriptor = v8::PropertyDescriptor::new_from_get_set(getter.into(), undefined);
    descriptor.set_enumerable(true);
    descriptor.set_configurable(false);
    let key = v8_str(scope, "top");
    global.define_property(scope, key.into(), &descriptor);
    replaceable_getter(scope, global, "frames", own_window);
    replaceable_getter(scope, global, "parent", parent);
    readonly(scope, global, "frameElement", frame_element);
    readonly(scope, global, "closed", closed);
}

fn own_window(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    let global = scope.get_current_context().global(scope);
    retval.set(global.into());
}

/// Whether the window's frame was removed from its page.
fn is_discarded(scope: &mut v8::PinScope<'_, '_>) -> bool {
    scope
        .get_current_context()
        .get_slot::<NodeRegistry>()
        .is_some_and(|registry| registry.discarded.get())
}

fn closed(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    retval.set_bool(is_discarded(scope));
}

/// Returns what `pick` finds in the window's place; a window without one is
/// its own parent and top, and a removed one has none.
fn related(
    scope: &mut v8::PinScope<'_, '_>,
    mut retval: v8::ReturnValue,
    pick: impl Fn(&Place) -> &v8::Global<v8::Object>,
) {
    let context = scope.get_current_context();
    if is_discarded(scope) {
        retval.set_null();
        return;
    }
    let window = match context.get_slot::<Place>() {
        Some(place) => v8::Local::new(scope, pick(&place)),
        None => context.global(scope),
    };
    retval.set(window.into());
}

fn parent(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    related(scope, retval, |place| &place.parent);
}

fn top(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    retval: v8::ReturnValue,
) {
    related(scope, retval, |place| &place.top);
}

fn frame_element(
    scope: &mut v8::PinScope<'_, '_>,
    _: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    retval.set_null();
    if !is_discarded(scope)
        && let Some(place) = scope.get_current_context().get_slot::<Place>()
        && let Some(element) = &place.element
    {
        retval.set(v8::Local::new(scope, element).into());
    }
}
