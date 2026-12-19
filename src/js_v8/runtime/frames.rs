//! Child browsing contexts for same-origin about:blank and srcdoc documents.
use std::cell::RefCell;
use std::rc::Rc;

use crate::dom::{Node, NodePtr};
use crate::html::Parser;
use crate::js_v8::node_create::{create_js_node, this_interface};
use crate::js_v8::tree::mutation::is_connected_to;

use super::frame_policy::FramePolicy;
use super::{NetworkTasks, NodeRegistry, WindowCapture, bootstrap, v8_str};

pub(in crate::js_v8) struct Frame {
    pub(super) context: v8::Global<v8::Context>,
    pub(super) window: Rc<RefCell<WindowCapture>>,
    pub(super) registry: Rc<NodeRegistry>,
    document: v8::Global<v8::Object>,
    source: Source,
    #[cfg(not(windows))]
    template: v8::Global<v8::ObjectTemplate>,
}

#[derive(PartialEq, Eq)]
pub(super) enum Source {
    Blank,
    Srcdoc(String),
    Url(url::Url, String),
}

impl Source {
    fn parse(&self) -> NodePtr {
        let html = match self {
            Self::Blank => "<html><head></head><body></body></html>",
            Self::Srcdoc(html) | Self::Url(_, html) => html,
        };
        Parser::new(html).parse_document()
    }

    fn url(&self) -> &str {
        match self {
            Self::Blank => "about:blank",
            Self::Srcdoc(_) => "about:srcdoc",
            Self::Url(url, _) => url.as_str(),
        }
    }
}

// Read the actual top-level WindowProxy, independent of expando properties.
struct Top(v8::Global<v8::Object>);

pub(in crate::js_v8) fn get_content_window(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    contents(scope, args, &mut retval, false);
}

pub(in crate::js_v8) fn get_content_document(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    mut retval: v8::ReturnValue,
) {
    contents(scope, args, &mut retval, true);
}

fn contents(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments,
    retval: &mut v8::ReturnValue,
    document: bool,
) {
    let Some(data) = this_interface(scope, &args, "HTMLIFrameElement") else {
        return;
    };
    retval.set_null();
    if !is_connected_to(&data.document, &data.node) {
        return;
    }
    let Some(id) = data.registry.node_id(&data.node) else {
        return;
    };
    let frames = data.registry.frames.borrow();
    let Some(frame) = frames.get(&id) else { return };
    let value = if document {
        if frame.registry.frame_policy.opaque_origin {
            return;
        }
        v8::Local::new(scope, &frame.document)
    } else {
        v8::Local::new(scope, &frame.context).global(scope)
    };
    retval.set(value.into());
}

/// Collect insertion work while the DOM mutation has no access to V8.
pub(in crate::js_v8) fn connected(registry: &NodeRegistry, roots: &[NodePtr]) {
    let Some(document) = registry.document.borrow().clone() else {
        return;
    };
    let mut pending = registry.pending_frames.borrow_mut();
    let mut stack: Vec<_> = roots.iter().rev().cloned().collect();
    while let Some(node) = stack.pop() {
        let borrowed = node.borrow();
        match &*borrowed {
            Node::Element(el) => {
                if el.tag_name == "iframe" && is_connected_to(&document, &node) {
                    pending.push(registry.register(node.clone()));
                }
                stack.extend(el.children.iter().rev().cloned());
                stack.extend(el.shadow_root.iter().cloned());
            }
            Node::Document { children, .. } => stack.extend(children.iter().rev().cloned()),
            _ => {}
        }
    }
}

pub(in crate::js_v8) fn source_changed(registry: &NodeRegistry, node: &NodePtr, id: u32) {
    if matches!(&*node.borrow(), Node::Element(el) if el.tag_name == "iframe") {
        registry.frame_requests.borrow_mut().remove(&id);
        registry.pending_frames.borrow_mut().push(id);
    }
}

/// Finish post-connection steps before returning control to page script.
pub(in crate::js_v8) fn activate_pending(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
) {
    if registry.pending_frames.borrow().is_empty() {
        return;
    }
    let Some(document) = registry.document.borrow().clone() else {
        return;
    };
    let pending = std::mem::take(&mut *registry.pending_frames.borrow_mut());
    for id in pending {
        let Some(node) = registry.lookup(id) else {
            continue;
        };
        if !is_connected_to(&document, &node) {
            continue;
        }
        let source = super::frame_navigation::frame_source(&node).or_else(|| {
            let target = super::frame_navigation::frame_url(registry, &node)?;
            let request = crate::fetch::http::frame::FrameLoad::start(
                target,
                registry.origin_url(),
                registry.capabilities.borrow().clone(),
            );
            registry.frame_requests.borrow_mut().insert(id, request);
            if registry.frames.borrow().contains_key(&id) {
                None
            } else {
                Some(Source::Blank)
            }
        });
        if let Some(source) = source {
            install_frame(scope, registry, id, node, source);
        } else if !registry.frame_requests.borrow().contains_key(&id) {
            registry.frames.borrow_mut().remove(&id);
        }
    }
}

pub(super) fn install_frame(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
    id: u32,
    node: NodePtr,
    source: Source,
) {
    let policy = registry.frame_policy.for_element(&node);
    if registry
        .frames
        .borrow()
        .get(&id)
        .is_some_and(|frame| frame.source == source && frame.registry.frame_policy == policy)
    {
        return;
    }
    let Some(document) = registry.document.borrow().clone() else {
        return;
    };
    let previous = registry.frames.borrow_mut().remove(&id);
    let element = create_js_node(scope, node, registry, &document);
    let frame = Rc::new(create_frame(
        scope,
        registry,
        element,
        source,
        previous.as_deref(),
        policy,
    ));
    registry
        .frame_loads
        .borrow_mut()
        .push((id, Rc::downgrade(&frame)));
    registry.frames.borrow_mut().insert(id, frame);
}

pub(super) fn deliver_load_events(
    scope: &mut v8::PinScope<'_, '_>,
    registry: &Rc<NodeRegistry>,
) -> bool {
    activate_pending(scope, registry);
    let progressed = super::frame_navigation::poll_requests(scope, registry);
    let loads = std::mem::take(&mut *registry.frame_loads.borrow_mut());
    let Some(hook) = super::super::internals::hook(scope, "__aurora_fire_load_event__") else {
        return false;
    };
    let global = scope.get_current_context().global(scope);
    let mut delivered = false;
    for (id, frame) in loads {
        let Some(frame) = frame.upgrade() else {
            continue;
        };
        if registry.frame_requests.borrow().contains_key(&id)
            || frame.registry.ready_state.get() != "complete"
        {
            registry
                .frame_loads
                .borrow_mut()
                .push((id, Rc::downgrade(&frame)));
            continue;
        }
        let Some(element) = registry.lookup_js_wrapper(scope, id) else {
            continue;
        };
        v8::tc_scope!(let scope, scope);
        let loaded = v8::Boolean::new(scope, true);
        if hook
            .call(scope, global.into(), &[element.into(), loaded.into()])
            .is_none()
        {
            log::warn!(target: "aurora::js", "iframe load: {}", super::exception_message(scope, "threw"));
        }
        delivered = true;
    }
    delivered || progressed
}

pub(super) fn has_pending_loads(registry: &NodeRegistry) -> bool {
    !registry.pending_frames.borrow().is_empty()
        || !registry.frame_loads.borrow().is_empty()
        || !registry.frame_requests.borrow().is_empty()
}

fn create_frame(
    scope: &mut v8::PinScope<'_, '_>,
    parent: &NodeRegistry,
    element: v8::Local<v8::Object>,
    source: Source,
    previous: Option<&Frame>,
    policy: FramePolicy,
) -> Frame {
    let document = source.parse();
    let mut registry = NodeRegistry::with_profile(parent.profile.clone());
    registry.frame_policy = policy;
    if !matches!(source, Source::Url(_, _)) {
        registry.creator_url = Some(parent.base_url());
    }
    let registry = Rc::new(registry);
    *registry.capabilities.borrow_mut() = if policy.opaque_origin {
        crate::identity::Capabilities::sandboxed()
    } else {
        parent.capabilities.borrow().clone()
    };
    *registry.document.borrow_mut() = Some(document.clone());
    registry
        .native_ce_reactions
        .set(parent.native_ce_reactions.get());
    *registry.url.borrow_mut() = url::Url::parse(source.url()).expect("frame URL");
    registry
        .ready_state
        .set(if matches!(source, Source::Blank) {
            "complete"
        } else {
            "loading"
        });
    let mut capture = WindowCapture::new();
    if !policy.opaque_origin
        && let Some(owner) = super::ctx_window(scope)
    {
        capture.session = owner.borrow().session.clone();
        capture.storage = owner.borrow().storage.clone();
    }
    let window = Rc::new(RefCell::new(capture));
    let network = Rc::new(RefCell::new(NetworkTasks::new(registry.clone())));

    let owner = scope.get_current_context();
    let parent_global = owner.global(scope);
    let top = owner
        .get_slot::<Top>()
        .unwrap_or_else(|| Rc::new(Top(v8::Global::new(scope, parent_global))));
    #[cfg(not(windows))]
    let (template, proxy) = if let Some(previous) = previous {
        let context = v8::Local::new(scope, &previous.context);
        let proxy = context.global(scope);
        let template = v8::Local::new(scope, &previous.template);
        super::super::v8_ext::detach_global(context);
        (template, Some(proxy.into()))
    } else {
        (super::frame_properties::global_template(scope), None)
    };
    #[cfg(windows)]
    let (template, proxy) = {
        let _ = previous;
        (super::frame_properties::global_template(scope), None)
    };
    let context = v8::Context::new(
        scope,
        v8::ContextOptions {
            global_template: Some(template),
            global_object: proxy,
            ..Default::default()
        },
    );
    if !policy.opaque_origin {
        context.set_security_token(owner.get_security_token(scope));
    } else {
        // Use a fresh token even when Context::new recycles a global proxy.
        let token = v8::Object::new(scope);
        context.set_security_token(token.into());
    }
    context.set_allow_generation_from_strings(policy.scripts_allowed);
    let scope = &mut v8::ContextScope::new(scope, context);
    context.set_slot(top.clone());
    bootstrap::initialize_window(scope, &document, &registry, &window, &network);
    let global = context.global(scope);
    let top = v8::Local::new(scope, &top.0);
    global.set(scope, v8_str(scope, "parent").into(), parent_global.into());
    global.set(scope, v8_str(scope, "top").into(), top.into());
    let element = if policy.opaque_origin {
        v8::null(scope).into()
    } else {
        element.into()
    };
    global.set(scope, v8_str(scope, "frameElement").into(), element);
    let wrapper = create_js_node(scope, document.clone(), &registry, &document);
    if policy.scripts_allowed && !matches!(source, Source::Blank) {
        super::frame_scripts::prepare(&registry, &document);
    }
    Frame {
        context: v8::Global::new(scope, context),
        window,
        registry,
        document: v8::Global::new(scope, wrapper),
        source,
        #[cfg(not(windows))]
        template: v8::Global::new(scope, template),
    }
}

/// Removal (including removal of an ancestor) discards the association even
/// when no script reads the getters between removal and reinsertion.
pub(in crate::js_v8) fn disconnect(registry: &NodeRegistry, removed: &NodePtr) {
    let survives = |id| {
        registry
            .lookup(id)
            .is_some_and(|node| !is_connected_to(removed, &node))
    };
    registry.frames.borrow_mut().retain(|id, _| survives(*id));
    registry
        .frame_requests
        .borrow_mut()
        .retain(|id, _| survives(*id));
}

/// Snapshot weak references so callbacks may remove themselves, siblings or
/// ancestors without holding a borrow of the frame tree across script.
pub(super) fn descendants(registry: &NodeRegistry) -> impl Iterator<Item = Rc<Frame>> + use<> {
    let mut frames = Vec::new();
    let mut pending: Vec<_> = registry.frames.borrow().values().cloned().collect();
    while let Some(frame) = pending.pop() {
        pending.extend(frame.registry.frames.borrow().values().cloned());
        frames.push(Rc::downgrade(&frame));
    }
    frames.into_iter().filter_map(|frame| frame.upgrade())
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.window.borrow_mut().messages.clear();
        self.window.borrow_mut().timers.clear();
        self.window.borrow_mut().animation_frames.clear();
        self.registry.frame_requests.borrow_mut().clear();
        self.registry.frames.borrow_mut().clear();
    }
}
