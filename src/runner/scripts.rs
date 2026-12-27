use crate::dom::NodePtr;

/// Source of a classic `<script>` element discovered in document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ScriptSource {
    Inline(String),
    External(String),
}

pub(crate) struct ExtractedScript {
    pub(crate) source: ScriptSource,
    pub(crate) node: NodePtr,
}

/// Embedded browsing contexts and media elements need a runtime even in a
/// document without any scripts of its own.
pub(crate) fn has_active_content(root: &NodePtr) -> bool {
    let kinds = ["iframe", "video", "audio"];
    root.subtree()
        .any(|node| kinds.iter().any(|kind| node.is_tag(kind)))
}

/// Collect classic scripts in document tree order.
pub(crate) fn extract_scripts(root: &NodePtr) -> Vec<ExtractedScript> {
    root.subtree()
        .filter(|node| node.is_tag("script"))
        .filter_map(extracted_script)
        .collect()
}

fn extracted_script(node: NodePtr) -> Option<ExtractedScript> {
    // `<script type="application/json">`, `type="module"`, `type="importmap"`,
    // etc. are not classic scripts. Feeding their contents to the classic-script
    // evaluator either throws a syntax error (JSON object literals, `import`/
    // `export`) or, worse, runs untrusted data as code. Skip anything that
    // isn't a classic JavaScript script.
    if !is_classic_script_type(node.attribute("type").as_deref()) {
        return None;
    }
    let source = match node.attribute("src") {
        Some(src) => ScriptSource::External(src),
        None => {
            let texts = |children: &[_]| children.iter().filter_map(NodePtr::text).collect();
            ScriptSource::Inline(node.read_children(texts))
        }
    };
    let is_empty = matches!(&source, ScriptSource::Inline(content) if content.is_empty());
    (!is_empty).then_some(ExtractedScript { source, node })
}

/// Mirrors the HTML spec's "JavaScript MIME type essence match": a missing or
/// empty `type` attribute means classic JS, a small set of legacy MIME types
/// also count, and everything else (including `module`, `importmap`, and data
/// blobs like `application/json`/`application/ld+json`) is something else.
pub(crate) fn is_classic_script_type(type_attr: Option<&str>) -> bool {
    let Some(raw) = type_attr else { return true };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "text/javascript"
            | "application/javascript"
            | "text/ecmascript"
            | "application/ecmascript"
            | "text/x-ecmascript"
            | "application/x-ecmascript"
            | "text/x-javascript"
            | "application/x-javascript"
            | "text/javascript1.0"
            | "text/javascript1.1"
            | "text/javascript1.2"
            | "text/javascript1.3"
            | "text/javascript1.4"
            | "text/javascript1.5"
            | "text/jscript"
            | "text/livescript"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::Node;

    #[test]
    fn deep_dom_parent_linking_and_script_extraction_preserve_order_without_stack_overflow() {
        let depth = 5_000;
        let leaf_script = Node::element("script", vec![Node::text("leaf()".to_string())]);
        let mut current = Node::element("div", vec![leaf_script]);
        for _ in 0..depth {
            current = Node::element("div", vec![current]);
        }
        let first_script = Node::element("script", vec![Node::text("first()".to_string())]);
        let last_script = Node::element("script", vec![Node::text("last()".to_string())]);
        let doc = Node::document(vec![first_script, current, last_script]);

        crate::dom::reparent_subtree(&doc);
        let scripts = extract_scripts(&doc);
        let sources: Vec<ScriptSource> = scripts.into_iter().map(|s| s.source).collect();
        assert_eq!(
            sources,
            vec![
                ScriptSource::Inline("first()".to_string()),
                ScriptSource::Inline("leaf()".to_string()),
                ScriptSource::Inline("last()".to_string()),
            ]
        );
    }
}
