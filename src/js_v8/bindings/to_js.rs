use std::rc::Rc;

use crate::dom::NodePtr;
use crate::js_v8::dom_exception::throw_dom_exception;
use crate::js_v8::node_create::{create_js_node, v8_str};
use crate::js_v8::registry::NodeRegistry;

use super::{Error, Fallible};

/// Conversion of a binding's Rust result back to JS.
pub(in crate::js_v8) trait ToJs {
    fn to_js<'s>(
        self,
        scope: &mut v8::PinScope<'s, '_>,
        registry: &Rc<NodeRegistry>,
    ) -> v8::Local<'s, v8::Value>;
}

impl ToJs for () {
    fn to_js<'s>(
        self,
        scope: &mut v8::PinScope<'s, '_>,
        _: &Rc<NodeRegistry>,
    ) -> v8::Local<'s, v8::Value> {
        v8::undefined(scope).into()
    }
}

impl ToJs for bool {
    fn to_js<'s>(
        self,
        scope: &mut v8::PinScope<'s, '_>,
        _: &Rc<NodeRegistry>,
    ) -> v8::Local<'s, v8::Value> {
        v8::Boolean::new(scope, self).into()
    }
}

impl ToJs for String {
    fn to_js<'s>(
        self,
        scope: &mut v8::PinScope<'s, '_>,
        _: &Rc<NodeRegistry>,
    ) -> v8::Local<'s, v8::Value> {
        v8_str(scope, &self).into()
    }
}

macro_rules! number_to_js {
    ($($t:ty),*) => {$(
        impl ToJs for $t {
            fn to_js<'s>(
                self,
                scope: &mut v8::PinScope<'s, '_>,
                _: &Rc<NodeRegistry>,
            ) -> v8::Local<'s, v8::Value> {
                v8::Number::new(scope, self as f64).into()
            }
        }
    )*};
}
number_to_js!(i8, u8, i16, u16, i32, u32, i64, u64, f32, f64);

impl ToJs for NodePtr {
    fn to_js<'s>(
        self,
        scope: &mut v8::PinScope<'s, '_>,
        registry: &Rc<NodeRegistry>,
    ) -> v8::Local<'s, v8::Value> {
        let document = registry
            .document
            .borrow()
            .clone()
            .unwrap_or_else(|| self.clone());
        create_js_node(scope, self, registry, &document).into()
    }
}

/// Interim `NodeList`/`HTMLCollection`: a fresh array, as before P2.3.
impl ToJs for Vec<NodePtr> {
    fn to_js<'s>(
        self,
        scope: &mut v8::PinScope<'s, '_>,
        registry: &Rc<NodeRegistry>,
    ) -> v8::Local<'s, v8::Value> {
        let array = v8::Array::new(scope, self.len() as i32);
        for (index, node) in self.into_iter().enumerate() {
            let wrapper = node.to_js(scope, registry);
            array.set_index(scope, index as u32, wrapper);
        }
        array.into()
    }
}

impl<T: ToJs> ToJs for Option<T> {
    fn to_js<'s>(
        self,
        scope: &mut v8::PinScope<'s, '_>,
        registry: &Rc<NodeRegistry>,
    ) -> v8::Local<'s, v8::Value> {
        match self {
            Some(value) => value.to_js(scope, registry),
            None => v8::null(scope).into(),
        }
    }
}

pub(in crate::js_v8) fn finish<T: ToJs>(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    result: Fallible<T>,
    rv: &mut v8::ReturnValue,
) {
    match result {
        Ok(value) => rv.set(value.to_js(scope, registry)),
        Err(Error::Type(message)) => {
            let message = v8_str(scope, &message);
            let error = v8::Exception::type_error(scope, message);
            scope.throw_exception(error);
        }
        Err(Error::Dom { name, message }) => {
            throw_dom_exception(scope, name, &message);
        }
        Err(Error::Pending) => {}
    }
}
