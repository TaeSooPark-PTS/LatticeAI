//! What the reusable start of a prompt is made of, and the cache key that follows from it.

use lattice_auth::TrustLabel;
use lattice_base::runtime::sha256_hex;
use lattice_harness_api::context::{ContextCategory, ContextSegment, Stability};
use lattice_harness_api::model::ToolSpec;

const EXTERNAL_TOOL_PREFIX: &str = "mcp.";

fn segment_label(segment: &ContextSegment) -> TrustLabel {
    match segment.category {
        ContextCategory::SystemPolicy | ContextCategory::ToolSchemas => TrustLabel::VerifiedLocal,
        ContextCategory::ProceduralMemory
        | ContextCategory::SemanticMemory
        | ContextCategory::EpisodicMemory
        | ContextCategory::RepoMap
        | ContextCategory::Retrieval => TrustLabel::LocalDocument,
        _ => TrustLabel::UntrustedPlugin,
    }
}

/// The label of everything that can end up in the stable prefix.
///
/// External servers describe their own tools, so their schemas are not trusted text.
pub(super) fn label(stable: &[ContextSegment], tools: &[ToolSpec]) -> TrustLabel {
    let segments = stable
        .iter()
        .filter(|segment| {
            matches!(
                segment.stability,
                Stability::Static | Stability::SessionStable
            )
        })
        .map(segment_label);
    let external = tools
        .iter()
        .filter(|tool| tool.name.starts_with(EXTERNAL_TOOL_PREFIX))
        .map(|_| TrustLabel::UntrustedPlugin);
    TrustLabel::join_all(segments.chain(external)).unwrap_or_default()
}

/// One key per prefix text and label, so a prefix never reuses an entry of lower trust.
pub(super) fn cache_key(prefix_hash: &str, label: TrustLabel) -> String {
    sha256_hex(&[prefix_hash, &format!("{label:?}")])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(category: ContextCategory) -> ContextSegment {
        ContextSegment::new(category, Stability::Static, "test", "text")
    }

    fn tool(name: &str) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            description: String::new(),
            parameters: serde_json::Value::Null,
        }
    }

    #[test]
    fn the_least_trusted_part_decides_the_label() {
        let policy = segment(ContextCategory::SystemPolicy);
        let memory = segment(ContextCategory::SemanticMemory);
        assert_eq!(label(&[], &[]), TrustLabel::UntrustedPlugin);
        assert_eq!(
            label(std::slice::from_ref(&policy), &[tool("read_file")]),
            TrustLabel::VerifiedLocal
        );
        assert_eq!(
            label(&[policy.clone(), memory], &[]),
            TrustLabel::LocalDocument
        );
        assert_eq!(
            label(&[policy], &[tool("mcp.shop.buy")]),
            TrustLabel::UntrustedPlugin
        );
    }

    #[test]
    fn the_same_text_under_another_label_has_another_key() {
        assert_ne!(
            cache_key("h", TrustLabel::VerifiedLocal),
            cache_key("h", TrustLabel::UntrustedPlugin)
        );
    }
}
