use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use lattice_harness_api::ids::ChunkId;
use lattice_harness_api::retrieval::{ChannelScore, RetrievalChannel, RRF_K};

#[derive(Debug, Clone, PartialEq)]
pub struct ChannelRanking {
    pub channel: RetrievalChannel,
    pub hits: Vec<(String, f32)>,
}

impl ChannelRanking {
    pub fn new(channel: RetrievalChannel) -> Self {
        Self {
            channel,
            hits: Vec::new(),
        }
    }

    pub fn push(&mut self, id: impl Into<String>, score: f32) {
        self.hits.push((id.into(), score));
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FusedHit {
    pub chunk_id: ChunkId,
    pub fused_score: f32,
    pub channel_scores: Vec<ChannelScore>,
}

pub fn rrf_contribution(rank: u32) -> f64 {
    1.0 / (f64::from(RRF_K) + f64::from(rank))
}

pub fn fuse(rankings: &[ChannelRanking]) -> Vec<FusedHit> {
    let mut per_id: BTreeMap<String, Vec<ChannelScore>> = BTreeMap::new();
    for ranking in rankings {
        let mut seen = BTreeSet::new();
        let mut rank = 0u32;
        for (id, score) in &ranking.hits {
            if !seen.insert(id.as_str()) {
                continue;
            }
            rank += 1;
            per_id.entry(id.clone()).or_default().push(ChannelScore {
                channel: ranking.channel,
                rank,
                score: *score,
            });
        }
    }
    let mut fused: Vec<(f64, FusedHit)> = per_id
        .into_iter()
        .map(|(id, mut scores)| {
            scores.sort_by(|a, b| a.channel.cmp(&b.channel).then(a.rank.cmp(&b.rank)));
            let mut parts: Vec<f64> = scores.iter().map(|s| rrf_contribution(s.rank)).collect();
            parts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
            let total: f64 = parts.iter().sum();
            (
                total,
                FusedHit {
                    chunk_id: ChunkId::new(id),
                    fused_score: total as f32,
                    channel_scores: scores,
                },
            )
        })
        .collect();
    fused.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.1.chunk_id.cmp(&b.1.chunk_id))
    });
    fused.into_iter().map(|(_, hit)| hit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranking(channel: RetrievalChannel, ids: &[&str]) -> ChannelRanking {
        let mut out = ChannelRanking::new(channel);
        for (index, id) in ids.iter().enumerate() {
            out.push(*id, 1.0 / (index as f32 + 1.0));
        }
        out
    }

    #[test]
    fn fused_score_is_the_sum_of_reciprocal_ranks_with_k_sixty() {
        let fused = fuse(&[
            ranking(RetrievalChannel::Bm25, &["a", "b", "c"]),
            ranking(RetrievalChannel::Dense, &["b", "a"]),
        ]);
        let ids: Vec<&str> = fused.iter().map(|hit| hit.chunk_id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
        let expected_ab = (1.0 / 61.0 + 1.0 / 62.0) as f32;
        assert_eq!(fused[0].fused_score, expected_ab);
        assert_eq!(fused[1].fused_score, expected_ab);
        assert_eq!(fused[2].fused_score, (1.0f64 / 63.0) as f32);
        assert_eq!(fused[0].channel_scores.len(), 2);
        assert_eq!(fused[0].channel_scores[0].channel, RetrievalChannel::Bm25);
        assert_eq!(fused[0].channel_scores[0].rank, 1);
        assert_eq!(fused[0].channel_scores[1].rank, 2);
    }

    #[test]
    fn ties_are_broken_by_chunk_id_ascending() {
        let fused = fuse(&[
            ranking(RetrievalChannel::Bm25, &["zeta"]),
            ranking(RetrievalChannel::Dense, &["alpha"]),
            ranking(RetrievalChannel::Graph, &["mid"]),
        ]);
        let ids: Vec<&str> = fused.iter().map(|hit| hit.chunk_id.as_str()).collect();
        assert_eq!(ids, vec!["alpha", "mid", "zeta"]);
        assert!(fused
            .iter()
            .all(|hit| hit.fused_score == fused[0].fused_score));
    }

    #[test]
    fn three_channel_sums_do_not_depend_on_channel_order() {
        let forward = fuse(&[
            ranking(RetrievalChannel::Bm25, &["x", "y", "z"]),
            ranking(RetrievalChannel::Dense, &["z", "x", "y"]),
            ranking(RetrievalChannel::Graph, &["y", "z", "x"]),
        ]);
        let reverse = fuse(&[
            ranking(RetrievalChannel::Graph, &["y", "z", "x"]),
            ranking(RetrievalChannel::Dense, &["z", "x", "y"]),
            ranking(RetrievalChannel::Bm25, &["x", "y", "z"]),
        ]);
        assert_eq!(forward, reverse);
        let ids: Vec<&str> = forward.iter().map(|hit| hit.chunk_id.as_str()).collect();
        assert_eq!(ids, vec!["x", "y", "z"]);
    }

    #[test]
    fn duplicate_ids_in_one_channel_keep_their_best_rank_only() {
        let fused = fuse(&[ranking(RetrievalChannel::Bm25, &["a", "a", "b"])]);
        assert_eq!(fused.len(), 2);
        assert_eq!(fused[1].chunk_id.as_str(), "b");
        assert_eq!(fused[1].channel_scores[0].rank, 2);
    }

    #[test]
    fn empty_rankings_fuse_to_nothing() {
        assert!(fuse(&[]).is_empty());
        assert!(fuse(&[ChannelRanking::new(RetrievalChannel::Dense)]).is_empty());
    }
}
