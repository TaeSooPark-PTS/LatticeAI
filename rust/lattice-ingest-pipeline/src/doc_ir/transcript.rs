use lattice_harness_api::perception::TranscriptSegment;
use lattice_store_api::graph::ChunkPiece;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// The most letters of one chunk, except for a longer single segment.
const CHUNK_CHARS: usize = 1_000;

/// Speech that was written down, with its place in time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub segments: Vec<TranscriptSegment>,
}

impl Transcript {
    /// One line for each segment.
    pub fn text(&self) -> String {
        lines(&self.segments)
    }
}

fn lines(segments: &[TranscriptSegment]) -> String {
    let texts: Vec<&str> = segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect();
    texts.join("\n")
}

/// Search chunks for a transcript. A segment is never cut, and each chunk names its time.
pub fn transcript_chunks(transcript: &Transcript) -> Vec<ChunkPiece> {
    let mut groups: Vec<&[TranscriptSegment]> = Vec::new();
    let (mut from, mut letters) = (0, 0);
    for (index, segment) in transcript.segments.iter().enumerate() {
        let more = segment.text.chars().count();
        if index > from && letters + more > CHUNK_CHARS {
            groups.push(&transcript.segments[from..index]);
            (from, letters) = (index, 0);
        }
        letters += more + 1;
    }
    groups.push(&transcript.segments[from..]);
    groups
        .into_iter()
        .filter_map(|group| {
            let (first, last) = (group.first()?, group.last()?);
            let fields = json!({
                "type": "transcript", "start_ms": first.start_ms, "end_ms": last.end_ms,
            });
            Some(ChunkPiece {
                text: lines(group),
                fields: fields.as_object().cloned().unwrap_or_default(),
                embedding: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_hold_whole_segments_and_their_time() {
        let segment = |index: u64, text: String| TranscriptSegment {
            start_ms: index * 1_000,
            end_ms: index * 1_000 + 900,
            text,
        };
        let transcript = Transcript {
            segments: (0..30)
                .map(|index| segment(index, "가".repeat(99)))
                .chain([segment(30, "나".repeat(2_000))])
                .collect(),
        };
        let chunks = transcript_chunks(&transcript);
        assert_eq!(chunks.len(), 4);
        assert_eq!(chunks[1].fields["start_ms"], 10_000);
        assert_eq!(chunks[1].fields["end_ms"], 19_900);
        let whole: Vec<&str> = chunks.iter().map(|chunk| chunk.text.as_str()).collect();
        assert_eq!(whole.join("\n"), transcript.text());
        assert!(transcript_chunks(&Transcript::default()).is_empty());
    }
}
