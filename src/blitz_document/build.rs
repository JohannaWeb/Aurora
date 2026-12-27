use blitz_dom::node::ShadowRootMode;
use blitz_dom::{Attribute, BaseDocument, DocumentConfig, DocumentMutator, NodeId};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};
use markup5ever::{LocalName, QualName, ns};

use crate::dom::{NodeKind, NodePtr, ShadowTreeBackend};
use crate::identity::Identity;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::BlitzDocument;
use super::attrs::attr_qual_name_from_str;
use super::mapping::legacy_node_key;
use super::net::{AuroraNetProvider, NetResourceState};
use super::paint::catch_stylo_panic;

impl BlitzDocument {
    fn config(
        base_url: Option<&str>,
        identity: &Identity,
        width: u32,
        height: u32,
        net_state: Arc<NetResourceState>,
    ) -> DocumentConfig {
        DocumentConfig {
            base_url: base_url.map(|s| s.to_string()),
            viewport: Some(Viewport::new(width, height, 1.0, ColorScheme::Light)),
            net_provider: Some(AuroraNetProvider::new(identity, base_url, net_state)),
            ..Default::default()
        }
    }

    #[allow(clippy::manual_filter)] // `resolve_inner` requires mutable ownership.
    pub fn try_from_html(
        html: &str,
        base_url: Option<&str>,
        identity: &Identity,
        width: u32,
        height: u32,
    ) -> Option<Self> {
        let net_state = Arc::new(NetResourceState::default());
        let config = Self::config(base_url, identity, width, height, net_state.clone());
        catch_stylo_panic("constructing Blitz document", || {
            let inner = HtmlDocument::from_html(html, config).into_inner();
            BlitzDocument {
                inner,
                identity: identity.clone(),
                base_url: base_url.and_then(|url| url::Url::parse(url).ok()),
                net_state,
                created: crate::clock::now(),
                layout_generation: 0,
                snapshot_generation: next_snapshot_generation(),
                viewport_size: (width, height),
                needs_resolve: false,
                healthy: true,
                consecutive_panics: 0,
                next_mirror_op_id: 1,
                last_mirror_mutation: None,
                legacy_to_blitz: BTreeMap::new(),
                blitz_to_legacy: BTreeMap::new(),
                video_image_handles: HashMap::new(),
                pending_gpu_video_frames: HashMap::new(),
                latest_video_frames: HashMap::new(),
            }
        })
        .and_then(|mut doc| if doc.resolve_inner() { Some(doc) } else { None })
    }

    /// Rebuilds this document from `dom` in place, keeping its identity,
    /// base URL, viewport and scroll, for when an incremental mirror mutation
    /// failed and the render tree no longer matches the DOM. Layout
    /// generations keep counting up so cached frames are not reused. Returns
    /// false, leaving the document untouched, if the new snapshot cannot be
    /// built.
    pub fn rebuild_from_dom(&mut self, dom: &NodePtr) -> bool {
        let (width, height) = self.viewport_size;
        let base_url = self.base_url.as_ref().map(url::Url::to_string);
        let Some(mut next) =
            Self::try_from_dom(dom, base_url.as_deref(), &self.identity, width, height)
        else {
            return false;
        };
        next.set_scroll_y(self.viewport_scroll_y());
        next.layout_generation += self.layout_generation;
        *self = next;
        true
    }

    #[allow(clippy::manual_filter)] // `resolve_inner` requires mutable ownership.
    pub fn try_from_dom(
        dom: &NodePtr,
        base_url: Option<&str>,
        identity: &Identity,
        width: u32,
        height: u32,
    ) -> Option<Self> {
        let net_state = Arc::new(NetResourceState::default());
        let config = Self::config(base_url, identity, width, height, net_state.clone());
        catch_stylo_panic("constructing Blitz document from DOM", || {
            let mut inner = BaseDocument::new(config);
            let root_id = inner.root_node().id;
            let mut legacy_to_blitz = BTreeMap::new();
            let mut blitz_to_legacy = BTreeMap::new();
            {
                let mut mutator = inner.mutate();
                let mut maps = BlitzNodeMaps {
                    legacy_to_blitz: &mut legacy_to_blitz,
                    blitz_to_legacy: &mut blitz_to_legacy,
                };
                maps.legacy_to_blitz.insert(legacy_node_key(dom), root_id);
                maps.blitz_to_legacy.insert(root_id, dom.clone());
                append_dom_children(&mut mutator, root_id, dom, &ns!(html), &mut maps);
            }
            BlitzDocument {
                inner,
                identity: identity.clone(),
                base_url: base_url.and_then(|url| url::Url::parse(url).ok()),
                net_state,
                created: crate::clock::now(),
                layout_generation: 0,
                snapshot_generation: next_snapshot_generation(),
                viewport_size: (width, height),
                needs_resolve: false,
                healthy: true,
                consecutive_panics: 0,
                next_mirror_op_id: 1,
                last_mirror_mutation: None,
                legacy_to_blitz,
                blitz_to_legacy,
                video_image_handles: HashMap::new(),
                pending_gpu_video_frames: HashMap::new(),
                latest_video_frames: HashMap::new(),
            }
        })
        .and_then(|mut doc| if doc.resolve_inner() { Some(doc) } else { None })
    }

    pub(super) fn node_namespace(&self, node_id: NodeId) -> Option<markup5ever::Namespace> {
        self.inner
            .get_node(node_id)
            .and_then(|node| node.data.downcast_element())
            .map(|element| element.name.ns.clone())
    }
}

fn next_snapshot_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn append_dom_children(
    mutator: &mut DocumentMutator<'_>,
    parent_id: NodeId,
    node: &NodePtr,
    parent_ns: &markup5ever::Namespace,
    maps: &mut BlitzNodeMaps<'_>,
) {
    for child in node.children() {
        let child_id = create_dom_node(mutator, &child, parent_ns, maps);
        mutator.append_children(parent_id, &[child_id]);
    }
}

pub(super) struct BlitzNodeMaps<'a> {
    pub(super) legacy_to_blitz: &'a mut BTreeMap<usize, NodeId>,
    pub(super) blitz_to_legacy: &'a mut BTreeMap<NodeId, NodePtr>,
}

impl BlitzNodeMaps<'_> {
    fn insert(&mut self, node: &NodePtr, id: NodeId) {
        self.legacy_to_blitz.insert(legacy_node_key(node), id);
        self.blitz_to_legacy.insert(id, node.clone());
    }
}

fn create_dom_node(
    mutator: &mut DocumentMutator<'_>,
    node: &NodePtr,
    parent_ns: &markup5ever::Namespace,
    maps: &mut BlitzNodeMaps<'_>,
) -> NodeId {
    if let Some(&existing) = maps.legacy_to_blitz.get(&legacy_node_key(node)) {
        return existing;
    }

    let data = node.read_data(str::to_string).unwrap_or_default();
    let id = match node.kind() {
        NodeKind::Text => mutator.create_text_node(&data),
        // Comments mirror 1:1 as Blitz comment nodes (Blitz's layout generates
        // no boxes for them), keeping child indices and insert-before anchors
        // aligned between the legacy DOM and the mirror. Attributes are never
        // tree children; an empty comment shows nothing.
        NodeKind::Comment | NodeKind::Attr => mutator.create_comment_node(&data),
        NodeKind::Document => {
            mutator.create_element(element_qual_name_from_str("div", parent_ns), Vec::new())
        }
        NodeKind::Element | NodeKind::Fragment => {
            let mirrored = |(name, value): (&String, &String)| Attribute {
                name: attr_qual_name_from_str(name),
                value: value.clone(),
            };
            let attrs = node.read_attributes(|it| it.iter().map(mirrored).collect());
            let tag = node.tag_name().unwrap_or_default();
            let name = element_qual_name_from_str(&tag, parent_ns);
            let child_ns = namespace_for_children(&tag, &name.ns);
            let id = mutator.create_element(name, attrs.unwrap_or_default());
            maps.insert(node, id);
            append_dom_children(mutator, id, node, &child_ns, maps);
            if let Some(shadow_root) = node.shadow_root() {
                attach_shadow_root(mutator, id, &shadow_root, ShadowRootMode::Open, maps);
            }
            return id;
        }
    };
    maps.insert(node, id);
    append_dom_children(mutator, id, node, parent_ns, maps);
    id
}

/// Gives `host_id` its shadow root, with the shadow tree in it.
pub(super) fn attach_shadow_root(
    mutator: &mut DocumentMutator<'_>,
    host_id: NodeId,
    shadow_root: &NodePtr,
    mode: ShadowRootMode,
    maps: &mut BlitzNodeMaps<'_>,
) {
    let id = mutator.attach_shadow(host_id, mode);
    maps.insert(shadow_root, id);
    append_dom_children(mutator, id, shadow_root, &ns!(html), maps);
}

pub(super) fn blitz_ids_for_dom_child(
    mutator: &mut DocumentMutator<'_>,
    child: &NodePtr,
    parent_ns: &markup5ever::Namespace,
    maps: &mut BlitzNodeMaps<'_>,
) -> Vec<NodeId> {
    if child.is_fragment() {
        child
            .children()
            .into_iter()
            .map(|child| create_dom_node(mutator, &child, parent_ns, maps))
            .collect()
    } else {
        vec![create_dom_node(mutator, child, parent_ns, maps)]
    }
}

pub(super) fn is_shadow_root_node(node: &NodePtr) -> bool {
    crate::dom::SyntheticShadowTreeBackend.is_shadow_root(node)
}

pub(super) fn element_qual_name_from_str(
    name: &str,
    parent_ns: &markup5ever::Namespace,
) -> QualName {
    QualName {
        prefix: None,
        ns: namespace_for_element(name, parent_ns),
        local: LocalName::from(name),
    }
}

fn namespace_for_element(name: &str, parent_ns: &markup5ever::Namespace) -> markup5ever::Namespace {
    let lower = name.to_ascii_lowercase();
    if lower == "svg" {
        ns!(svg)
    } else if lower == "math" {
        ns!(mathml)
    } else if *parent_ns == ns!(svg) {
        ns!(svg)
    } else if *parent_ns == ns!(mathml) {
        ns!(mathml)
    } else {
        ns!(html)
    }
}

pub(super) fn namespace_for_children(
    name: &str,
    element_ns: &markup5ever::Namespace,
) -> markup5ever::Namespace {
    if *element_ns == ns!(svg) && name.eq_ignore_ascii_case("foreignObject") {
        ns!(html)
    } else {
        element_ns.clone()
    }
}
