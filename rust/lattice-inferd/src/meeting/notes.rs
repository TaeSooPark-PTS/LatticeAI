use std::collections::HashSet;

use lattice_harness_api::perception::TranscriptSegment;
use lattice_store_api::graph::{EdgeSpec, NodeSpec};
use lattice_store_api::mutation::MutationBatch;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::actions::{action_in, Owner};
use super::due::{due_in, Day, Due};
use super::recorder::{Segment, Source};
use crate::models::hex;
use crate::tts::sentences;

/// A sentence goes on in the next segment of the same source when the pause is shorter.
const SAME_SENTENCE_MS: u64 = 1_500;
const TITLE_LETTERS: usize = 80;

/// What the host knows about a meeting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meeting {
    pub id: String,
    pub title: String,
    /// The local date and time of the beginning, as in `2027-03-05T10:00:00+09:00`.
    pub started_at: String,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub visibility: Option<String>,
    /// The graph node of the recording or its transcript, when there is one.
    #[serde(default)]
    pub source_node: Option<String>,
}

/// The moment that supports an action item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    pub segment: String,
    pub source: Source,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionItem {
    pub id: String,
    pub text: String,
    pub owner: Owner,
    pub due: Option<Due>,
    /// Never empty.
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeetingNotes {
    pub meeting: Meeting,
    /// What was said, without what one source only repeated from the other.
    pub segments: Vec<Segment>,
    pub actions: Vec<ActionItem>,
}

fn bare(text: &str) -> HashSet<String> {
    text.split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|letter| letter.is_alphanumeric())
                .collect::<String>()
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

/// Whether the microphone only heard what the computer was playing.
fn repeats(heard: &Segment, played: &Segment) -> bool {
    let shared = heard
        .end_ms
        .min(played.end_ms)
        .saturating_sub(heard.start_ms.max(played.start_ms));
    if shared * 2 < heard.end_ms - heard.start_ms {
        return false;
    }
    let (heard, played) = (bare(&heard.text), bare(&played.text));
    let common = heard.intersection(&played).count();
    common * 10 >= heard.len() * 7
}

fn without_echo(segments: &[Segment]) -> Vec<Segment> {
    segments
        .iter()
        .filter(|segment| !segment.text.is_empty())
        .filter(|segment| {
            segment.source == Source::System
                || !segments.iter().any(|other| {
                    other.source == Source::System
                        && !other.text.is_empty()
                        && repeats(segment, other)
                })
        })
        .cloned()
        .collect()
}

struct Spoken<'a> {
    text: String,
    from: Vec<&'a Segment>,
}

/// Joins what one source said across short pauses, and splits it into sentences.
fn spoken(segments: &[Segment]) -> Vec<Spoken<'_>> {
    let mut found = Vec::new();
    for source in [Source::Microphone, Source::System] {
        let mut waiting: Option<Spoken<'_>> = None;
        for segment in segments.iter().filter(|segment| segment.source == source) {
            let mut pieces = sentences(&segment.text).into_iter();
            let near = waiting
                .as_ref()
                .and_then(|spoken| spoken.from.last())
                .is_some_and(|last| segment.start_ms <= last.end_ms + SAME_SENTENCE_MS);
            if let Some(mut open) = waiting.take() {
                if near {
                    if let Some(first) = pieces.next() {
                        open.text = format!("{} {first}", open.text);
                        open.from.push(segment);
                    }
                }
                found.push(open);
            }
            found.extend(pieces.map(|text| Spoken {
                text,
                from: vec![segment],
            }));
            let unfinished = found.last().is_some_and(|last| {
                last.from.last() == Some(&segment)
                    && last
                        .text
                        .ends_with(|end: char| end.is_alphanumeric() || end == ',')
                    && action_in(&last.text).is_none()
            });
            if unfinished {
                waiting = found.pop();
            }
        }
        found.extend(waiting);
    }
    found.sort_by_key(|spoken| spoken.from.first().map(|segment| segment.start_ms));
    found
}

fn item_id(meeting: &Meeting, spoken: &Spoken<'_>) -> String {
    let mut digest = Sha256::new();
    let scope = meeting.workspace_id.as_deref().unwrap_or_default();
    for part in [scope, &meeting.id, &spoken.text] {
        digest.update(part.as_bytes());
        digest.update([0]);
    }
    for segment in &spoken.from {
        digest.update(segment.start_ms.to_le_bytes());
    }
    let digest = hex(&digest.finalize());
    format!("action_item:{}", &digest[..24])
}

/// Makes the notes. The same segments always give the same notes with the same names.
pub fn notes(meeting: Meeting, segments: &[Segment]) -> MeetingNotes {
    let today = Day::parse(&meeting.started_at);
    let segments = without_echo(segments);
    let actions = spoken(&segments)
        .iter()
        .filter_map(|spoken| {
            let action = action_in(&spoken.text)?;
            Some(ActionItem {
                id: item_id(&meeting, spoken),
                due: due_in(&action.text, today),
                text: action.text,
                owner: action.owner,
                evidence: spoken
                    .from
                    .iter()
                    .map(|segment| Evidence {
                        segment: segment.key.clone(),
                        source: segment.source,
                        start_ms: segment.start_ms,
                        end_ms: segment.end_ms,
                    })
                    .collect(),
            })
        })
        .collect();
    MeetingNotes {
        meeting,
        segments,
        actions,
    }
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn shortened(text: &str) -> String {
    if text.chars().count() <= TITLE_LETTERS {
        return text.to_owned();
    }
    text.chars()
        .take(TITLE_LETTERS - 1)
        .chain(std::iter::once('…'))
        .collect()
}

impl MeetingNotes {
    /// The transcript as every other transcriber gives it.
    pub fn transcript(&self) -> Vec<TranscriptSegment> {
        self.segments
            .iter()
            .map(|segment| TranscriptSegment {
                start_ms: segment.start_ms,
                end_ms: segment.end_ms,
                text: segment.text.clone(),
            })
            .collect()
    }

    pub fn node_id(&self) -> String {
        let mut digest = Sha256::new();
        let scope = self.meeting.workspace_id.as_deref().unwrap_or_default();
        digest.update(scope.as_bytes());
        digest.update([0]);
        digest.update(self.meeting.id.as_bytes());
        let digest = hex(&digest.finalize());
        format!("meeting:{}", &digest[..24])
    }

    fn node(&self, id: String, node_type: &str, title: &str, metadata: Value) -> NodeSpec {
        NodeSpec {
            id,
            node_type: node_type.into(),
            title: shortened(title),
            metadata: object(metadata),
            owner: self.meeting.owner.clone(),
            workspace_id: self.meeting.workspace_id.clone(),
            visibility: self.meeting.visibility.clone(),
            ..NodeSpec::default()
        }
    }

    /// The meeting, its action items and the links to their evidence, for the graph writer.
    /// The items are marked as suggestions until the user takes them.
    pub fn graph(&self) -> MutationBatch {
        let meeting_id = self.node_id();
        let end = self.segments.iter().map(|segment| segment.end_ms).max();
        let mut nodes = vec![self.node(
            meeting_id.clone(),
            "Meeting",
            &self.meeting.title,
            json!({
                "started_at": self.meeting.started_at,
                "duration_ms": end.unwrap_or(0),
                "segment_count": self.segments.len(),
                "action_count": self.actions.len(),
                "source_node": self.meeting.source_node,
            }),
        )];
        let mut edges = Vec::new();
        for action in &self.actions {
            nodes.push(self.node(
                action.id.clone(),
                "ActionItem",
                &action.text,
                json!({
                    "status": "suggested",
                    "text": action.text,
                    "assignee": action.owner,
                    "due": action.due,
                    "evidence": action.evidence,
                    "source_node": meeting_id,
                }),
            ));
            let start = action.evidence.first().map(|evidence| evidence.start_ms);
            let end = action.evidence.last().map(|evidence| evidence.end_ms);
            let moment = object(json!({ "start_ms": start, "end_ms": end }));
            let edge = |from: &str, to: &str, edge_type: &str| EdgeSpec {
                from_node: from.to_owned(),
                to_node: to.to_owned(),
                edge_type: edge_type.to_owned(),
                weight: 1.0,
                metadata: moment.clone(),
                legacy_label: None,
            };
            edges.push(edge(&meeting_id, &action.id, "contains"));
            if let Some(source) = &self.meeting.source_node {
                edges.push(edge(&action.id, source, "derived_from"));
            }
        }
        MutationBatch::overlay(nodes, edges)
    }
}

#[cfg(test)]
mod tests {
    use lattice_store_api::mutation::GraphMutation;

    use super::*;

    fn segment(source: Source, start_ms: u64, end_ms: u64, text: &str) -> Segment {
        Segment {
            key: format!("k{start_ms}"),
            source,
            start_ms,
            end_ms,
            text: text.into(),
        }
    }

    fn meeting() -> Meeting {
        Meeting {
            id: "m1".into(),
            title: "주간 회의".into(),
            started_at: "2026-12-24T10:00:00+09:00".into(),
            workspace_id: Some("w1".into()),
            source_node: Some("audio:1".into()),
            ..Meeting::default()
        }
    }

    #[test]
    fn items_point_to_the_moments_in_which_they_were_said() {
        use Source::{Microphone, System};
        let segments = [
            segment(System, 0, 2_000, "회의 시작하겠습니다. 매출부터 볼까요?"),
            segment(Microphone, 2_500, 5_000, "제가 내일까지 초안을"),
            segment(Microphone, 5_800, 7_000, "보내겠습니다. 네."),
            segment(System, 7_500, 9_000, "김 대리님은 계약서 검토해 주세요"),
            segment(System, 20_000, 21_000, ""),
        ];
        let notes = notes(meeting(), &segments);
        assert_eq!(notes.segments.len(), 4);
        assert_eq!(notes.actions.len(), 2, "{:?}", notes.actions);
        let [first, second] = notes.actions.as_slice() else {
            return;
        };
        assert_eq!(first.text, "제가 내일까지 초안을 보내겠습니다.");
        assert_eq!(first.owner, Owner::Speaker);
        let on = first.due.as_ref().and_then(|due| due.on.as_deref());
        assert_eq!(on, Some("2026-12-25"));
        let times: Vec<_> = first
            .evidence
            .iter()
            .map(|evidence| (evidence.start_ms, evidence.end_ms))
            .collect();
        assert_eq!(times, [(2_500, 5_000), (5_800, 7_000)]);
        let name = "김 대리님".into();
        assert_eq!(second.owner, Owner::Person { name });
    }

    #[test]
    fn what_the_microphone_picked_up_from_the_speaker_is_said_once() {
        let line = "We need to fix the build today.";
        let segments = [
            segment(Source::System, 1_000, 3_000, line),
            segment(
                Source::Microphone,
                1_050,
                3_100,
                "we need to fix the bill today",
            ),
            segment(Source::Microphone, 8_000, 9_000, line),
        ];
        let notes = notes(meeting(), &segments);
        assert_eq!(notes.segments.len(), 2);
        assert_eq!(notes.actions.len(), 2);
        assert_ne!(notes.actions[0].id, notes.actions[1].id);
    }

    #[test]
    fn the_graph_holds_the_meeting_first_and_links_every_item() {
        let segments = [segment(
            Source::Microphone,
            4_000,
            6_000,
            "I'll send the report by Monday.",
        )];
        let notes = notes(meeting(), &segments);
        let batch = notes.graph();
        assert_eq!(
            serde_json::to_value(&batch).ok(),
            serde_json::to_value(super::notes(meeting(), &segments).graph()).ok()
        );
        let mut mutations = batch.mutations.iter();
        let Some(GraphMutation::UpsertNode { node }) = mutations.next() else {
            panic!("no meeting");
        };
        assert_eq!(
            (node.node_type.as_str(), node.id.clone()),
            ("Meeting", notes.node_id())
        );
        let Some(GraphMutation::UpsertNode { node }) = mutations.next() else {
            panic!("no item");
        };
        assert_eq!(node.metadata["due"]["on"], "2026-12-28");
        assert_eq!(node.metadata["evidence"][0]["start_ms"], 4_000);
        assert_eq!(node.workspace_id.as_deref(), Some("w1"));
        let edges: Vec<_> = mutations
            .filter_map(|mutation| match mutation {
                GraphMutation::UpsertEdge { edge } => Some(edge),
                _ => None,
            })
            .collect();
        assert_eq!(edges.len(), 2);
        assert!(edges.iter().all(|edge| edge.metadata["end_ms"] == 6_000));
        assert_eq!(edges[1].to_node, "audio:1");
    }
}
