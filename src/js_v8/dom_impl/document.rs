use std::rc::Rc;

use crate::dom::{NodePtr, qualified_name};
use crate::js_v8::bindings::{DocumentMembers, Error, Fallible};
use crate::js_v8::collections::{Collection, View};
use crate::js_v8::editing::commands;
use crate::js_v8::location;
use crate::js_v8::node_create::{child_nodes_of, node_type};
use crate::js_v8::registry::NodeRegistry;
use crate::js_v8::selectors::{self, Selectors};
use crate::js_v8::tree::mutation;

use super::{Dom, Scope, attribute, element_children};

/// <https://dom.spec.whatwg.org/#scope-match-a-selectors-string>: an
/// invalid selector throws SyntaxError.
pub(super) fn parse_selectors(selectors: &str) -> Fallible<Selectors> {
    selectors::parse(selectors).ok_or_else(|| Error::Dom {
        name: "SyntaxError",
        message: format!("'{selectors}' is not a valid selector."),
    })
}

/// The node's descendant elements in tree order (template contents and
/// shadow trees are not descendants).
pub(in crate::js_v8) fn descendant_elements(node: &NodePtr, out: &mut Vec<NodePtr>) {
    for child in child_nodes_of(node) {
        if node_type(&child) == 1 {
            out.push(child.clone());
        }
        descendant_elements(&child, out);
    }
}

/// <https://dom.spec.whatwg.org/#concept-getelementsbytagname>, in an HTML
/// document.
pub(in crate::js_v8) fn elements_by_tag_name(root: &NodePtr, name: &str) -> Vec<NodePtr> {
    let mut all = Vec::new();
    descendant_elements(root, &mut all);
    if name == "*" {
        return all;
    }
    let html_name = name.to_ascii_lowercase();
    all.retain(|el| {
        let name = if el.is_html() { &html_name } else { name };
        el.read_name(|it| qualified_name(it) == name) == Some(true)
    });
    all
}

/// <https://dom.spec.whatwg.org/#concept-getelementsbyclassname>: elements
/// carrying every class in `names` (split on ASCII whitespace).
pub(in crate::js_v8) fn elements_by_class_name(root: &NodePtr, names: &str) -> Vec<NodePtr> {
    let ascii_ws = |c: char| matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' ');
    let wanted: Vec<&str> = names.split(ascii_ws).filter(|s| !s.is_empty()).collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut all = Vec::new();
    descendant_elements(root, &mut all);
    all.retain(|el| {
        let class = attribute(el, "class").unwrap_or_default();
        let have: Vec<&str> = class.split(ascii_ws).collect();
        wanted.iter().all(|name| have.contains(name))
    });
    all
}

/// The page's address; a document that script made has none.
fn document_url(registry: &NodeRegistry, document: &NodePtr) -> String {
    if registry.is_page(document) {
        location::url(registry).into()
    } else {
        "about:blank".into()
    }
}

impl DocumentMembers for Dom {
    /// <https://html.spec.whatwg.org/multipage/interaction.html#dom-documentorshadowroot-activeelement>:
    /// the focused element while it is connected, else the body (or the
    /// document element).
    fn active_element(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
    ) -> Fallible<Option<NodePtr>> {
        let focused = registry.focused.borrow().clone();
        if let Some(focused) = focused.filter(|f| mutation::is_connected_to(this, f)) {
            return Ok(Some(focused));
        }
        Ok(elements_by_tag_name(this, "body")
            .into_iter()
            .next()
            .or_else(|| element_children(this).next()))
    }

    /// <https://dom.spec.whatwg.org/#dom-document-url>
    fn url(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(document_url(registry, this))
    }

    /// <https://dom.spec.whatwg.org/#dom-document-documenturi>
    fn document_uri(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        Ok(document_url(registry, this))
    }

    /// <https://html.spec.whatwg.org/multipage/browsers.html#dom-document-domain>:
    /// the host, or "" for URLs without one.
    fn domain(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        if !registry.is_page(this) {
            return Ok(String::new());
        }
        Ok(location::url(registry)
            .host_str()
            .unwrap_or_default()
            .to_string())
    }

    /// The `document.domain` setter only accepts the host or a suffix of it,
    /// and as origins are never relaxed here, has no effect.
    fn set_domain(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        _: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        let url = location::url(registry);
        let host = url.host_str().unwrap_or_default();
        let value = value.to_ascii_lowercase();
        let allowed = !value.is_empty()
            && (host == value
                || (host.ends_with(&value) && host[..host.len() - value.len()].ends_with('.')));
        if allowed {
            Ok(())
        } else {
            Err(Error::Dom {
                name: "SecurityError",
                message: format!("'{value}' is not a suffix of '{host}'."),
            })
        }
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-cookie>: a
    /// document without a window has none.
    fn cookie(_: Scope, registry: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<String> {
        if !registry.is_page(this) {
            return Ok(String::new());
        }
        Ok(registry
            .profile
            .cookies()
            .script_cookies(&location::url(registry)))
    }

    fn set_cookie(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        this: &NodePtr,
        value: String,
    ) -> Fallible<()> {
        if !registry.is_page(this) {
            return Ok(());
        }
        registry
            .profile
            .cookies()
            .set_script_cookie(&location::url(registry), &value);
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-document-getelementsbytagname>
    fn get_elements_by_tag_name(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
    ) -> Fallible<Collection> {
        Ok(Collection::named(View::ByTag, this, name))
    }

    /// <https://dom.spec.whatwg.org/#dom-document-getelementsbyclassname>
    fn get_elements_by_class_name(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        names: String,
    ) -> Fallible<Collection> {
        Ok(Collection::named(View::ByClass, this, names))
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-images>
    fn images(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Collection> {
        Ok(Collection::live(View::Images, this))
    }

    /// <https://html.spec.whatwg.org/multipage/obsolete.html#dom-document-anchors>
    fn anchors(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Collection> {
        Ok(Collection::live(View::Anchors, this))
    }

    /// <https://html.spec.whatwg.org/multipage/obsolete.html#dom-document-applets>:
    /// always empty.
    fn applets(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Collection> {
        Ok(Collection::live(View::Applets, this))
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-getelementsbyname>
    fn get_elements_by_name(
        _: Scope,
        _: &Rc<NodeRegistry>,
        this: &NodePtr,
        name: String,
    ) -> Fallible<Collection> {
        Ok(Collection::named(View::ByName, this, name))
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-embeds>
    fn embeds(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Collection> {
        Ok(Collection::live(View::Embeds, this))
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-plugins>:
    /// the same elements as `embeds`.
    fn plugins(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Collection> {
        Ok(Collection::live(View::Embeds, this))
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-links>:
    /// `a` and `area` elements with an `href`.
    fn links(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Collection> {
        Ok(Collection::live(View::Links, this))
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-forms>
    fn forms(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Collection> {
        Ok(Collection::live(View::Forms, this))
    }

    fn exec_command(
        scope: Scope,
        registry: &Rc<NodeRegistry>,
        _: &NodePtr,
        name: String,
        _show_ui: bool,
        value: String,
    ) -> Fallible<bool> {
        Ok(commands::exec(scope, registry, &name, &value))
    }

    fn query_command_enabled(
        _: Scope,
        registry: &Rc<NodeRegistry>,
        _: &NodePtr,
        name: String,
    ) -> Fallible<bool> {
        Ok(commands::is_enabled(registry, &name))
    }

    fn query_command_supported(
        _: Scope,
        _: &Rc<NodeRegistry>,
        _: &NodePtr,
        name: String,
    ) -> Fallible<bool> {
        Ok(commands::is_supported(&name))
    }

    /// <https://html.spec.whatwg.org/multipage/dom.html#dom-document-scripts>
    fn scripts(_: Scope, _: &Rc<NodeRegistry>, this: &NodePtr) -> Fallible<Collection> {
        Ok(Collection::live(View::Scripts, this))
    }
}
