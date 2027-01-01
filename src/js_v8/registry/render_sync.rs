//! What script's side has to do with the rendering of its page. Both work on
//! the same nodes, so nothing has to be passed on when those change.

use std::cell::RefCell;
use std::rc::Rc;

use crate::blitz_document::BlitzDocument;
use crate::dom::NodePtr;
use crate::identity::{Capabilities, Identity};

use super::NodeRegistry;

impl NodeRegistry {
    pub(in crate::js_v8) fn set_render_document(
        &self,
        render_document: Option<Rc<RefCell<BlitzDocument>>>,
    ) {
        let viewport = render_document
            .as_ref()
            .map(|doc| doc.borrow().viewport_css_size());
        self.last_viewport.set(viewport);
        if let Some(doc) = render_document.as_ref() {
            let scroll_y = self.scroll.get().1;
            if scroll_y != 0.0 {
                doc.borrow_mut().set_scroll_y(scroll_y);
            }
        }
        *self.render_document.borrow_mut() = render_document;
        crate::js_v8::editing::show_all(self);
    }

    pub(in crate::js_v8) fn render_document(&self) -> Option<Rc<RefCell<BlitzDocument>>> {
        self.render_document.borrow().clone()
    }

    /// The document that has the stylesheets. That of a window that isn't
    /// drawn, such as a frame's, is there for them only and loads nothing.
    pub(in crate::js_v8) fn style_document(&self) -> Option<Rc<RefCell<BlitzDocument>>> {
        if let Some(document) = self.render_document() {
            return Some(document);
        }
        let mut unrendered = self.unrendered_styles.borrow_mut();
        if unrendered.is_none() {
            let identity = Identity::from_capabilities(Capabilities::sandboxed());
            let document = BlitzDocument::try_from_html("", None, &identity, 1, 1)?;
            *unrendered = Some(Rc::new(RefCell::new(document)));
        }
        unrendered.clone()
    }

    /// Hit-test a viewport point against the Blitz layout, returning the
    /// deepest DOM node at that point. Backs `document.elementFromPoint`.
    pub(in crate::js_v8) fn hit_test(&self, x: f32, y: f32) -> Option<NodePtr> {
        let render_document = self.laid_out_render_document()?;
        render_document.borrow().hit_test_viewport_point(x, y)
    }
}
