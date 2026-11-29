use super::*;

fn input(workspace: &str) -> CommunityInput {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for group in 0..4 {
        for member in 0..5 {
            nodes.push(CommunityNode {
                id: format!("n{group}-{member}"),
                title: format!("Topic {group} note {member}"),
                node_type: "Document".into(),
                summary: format!("topic{group} covers subject{group} in depth"),
            });
        }
        let base = group * 5;
        for a in 0..5 {
            for b in (a + 1)..5 {
                edges.push((base + a, base + b, 1.0));
            }
        }
    }
    edges.push((4, 5, 1.0));
    CommunityInput {
        workspace_id: workspace.into(),
        nodes,
        edges,
        shared_only: true,
    }
}

#[test]
fn compute_summarizes_every_level_with_stable_ids() {
    let result = compute(input("ws"), "2026-11-29T00:00:00".into());
    assert_eq!(result.levels.len(), 3);
    assert_eq!(result.at_level(0).count(), 4);
    let first = result.at_level(0).next().unwrap();
    assert!(first.community_id.starts_with("ws:L0:"));
    assert!(first.summary.contains("Recurring themes"));
    assert!(first.parent_id.is_some());
    assert_eq!(
        compute(input("ws"), "later".into()).summaries,
        result.summaries
    );
    assert_ne!(compute(input("other"), "x".into()).digest, result.digest);
    let payload = communities_payload(&result, 0, 2);
    assert_eq!(payload["communities"].as_array().unwrap().len(), 2);
    assert_eq!(payload["node_count"], 20);
    assert_eq!(payload["level_counts"]["0"], 4);
    assert!(payload["modularity"].as_f64().unwrap() > 0.5);
}
