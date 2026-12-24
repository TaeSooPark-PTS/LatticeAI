//! The meetings of one person: kept while they are heard, read, removed, and put into the graph.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::meetings::{MeetingRecord, MeetingSegment};
use lattice_graph_store::graph_write::spatial::Partition;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_inferd::meeting::{notes, Meeting, MeetingNotes, Segment, Source};
use lattice_ingest_pipeline::doc_ir::{transcript_chunks, DocIR, Transcript};
use lattice_store_api::graph::IngestContentRequest;
use lattice_store_api::mutation::{GraphMutation, GraphWritePort};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{detail, Person, SpeechState};

/// The meetings of one person in one workspace.
#[derive(Clone)]
pub struct Notebook {
    writer: GraphWriter,
    owner: Partition,
}

fn source_name(source: Source) -> &'static str {
    match source {
        Source::Microphone => "microphone",
        Source::System => "system",
    }
}

fn spoken(segment: MeetingSegment) -> Segment {
    Segment {
        key: segment.key,
        source: if segment.source == "system" {
            Source::System
        } else {
            Source::Microphone
        },
        start_ms: segment.start_ms,
        end_ms: segment.end_ms,
        text: segment.text,
    }
}

fn told(error: CoreError) -> String {
    match error {
        CoreError::InvalidRequest(reason) => reason,
        other => {
            tracing::warn!("meetings: {other}");
            "the meeting could not be stored".into()
        }
    }
}

impl Notebook {
    pub fn new(writer: GraphWriter, user: &str, workspace: &str) -> Self {
        Self {
            writer,
            owner: Partition {
                owner: user.into(),
                workspace: workspace.into(),
            },
        }
    }

    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&GraphWriter, &Partition) -> Result<T, CoreError> + Send + 'static,
    ) -> Result<T, String> {
        let own = self.clone();
        tokio::task::spawn_blocking(move || work(&own.writer, &own.owner))
            .await
            .map_err(|error| error.to_string())?
            .map_err(told)
    }

    /// Opens a meeting and returns what an earlier hearing of it has written down.
    pub async fn begin(
        &self,
        id: &str,
        title: &str,
        started_at: &str,
    ) -> Result<Vec<Segment>, String> {
        let (id, title, started_at) = (id.to_owned(), title.to_owned(), started_at.to_owned());
        self.with(move |writer, owner| {
            writer.begin_meeting(owner, &id, &title, &started_at)?;
            let known = writer.meeting_segments(owner, &id)?;
            Ok(known.into_iter().map(spoken).collect())
        })
        .await
    }

    pub async fn keep(&self, id: &str, segment: Segment) -> Result<(), String> {
        let id = id.to_owned();
        self.with(move |writer, owner| {
            let segment = MeetingSegment {
                source: source_name(segment.source).into(),
                key: segment.key,
                start_ms: segment.start_ms,
                end_ms: segment.end_ms,
                text: segment.text,
            };
            writer.save_meeting_segment(owner, &id, &segment)
        })
        .await
    }

    pub async fn close(&self, id: &str) {
        let id = id.to_owned();
        let closed = self.with(move |writer, owner| writer.close_meeting(owner, &id, None));
        if let Err(error) = closed.await {
            tracing::warn!("a meeting was not closed: {error}");
        }
    }

    /// The meeting as the notes and the graph know it.
    pub fn meeting(
        &self,
        id: &str,
        title: &str,
        started_at: &str,
        source_node: Option<String>,
    ) -> Meeting {
        Meeting {
            id: id.into(),
            title: title.into(),
            started_at: started_at.into(),
            owner: Some(self.owner.owner.clone()).filter(|owner| !owner.is_empty()),
            workspace_id: Some(self.owner.workspace.clone()),
            visibility: Some("private".into()),
            source_node,
        }
    }

    /// The notes that follow from what is kept, made without a model.
    async fn notes(&self, id: &str) -> Result<Option<(MeetingRecord, MeetingNotes)>, String> {
        let wanted = id.to_owned();
        let found = self
            .with(move |writer, owner| {
                let Some(record) = writer.meeting(owner, &wanted)? else {
                    return Ok(None);
                };
                Ok(Some((record, writer.meeting_segments(owner, &wanted)?)))
            })
            .await?;
        Ok(found.map(|(record, segments)| {
            let segments: Vec<Segment> = segments.into_iter().map(spoken).collect();
            let meeting = self.meeting(
                &record.id,
                &record.title,
                &record.started_at,
                record.source_node.clone(),
            );
            (record, notes(meeting, &segments))
        }))
    }

    /// Puts the transcript, the meeting and the chosen actions into the graph as one person's
    /// decision, and returns the node of the transcript.
    async fn confirm(&self, mut notes: MeetingNotes, chosen: Vec<String>) -> Result<Value, String> {
        notes.actions.retain(|action| chosen.contains(&action.id));
        self.with(move |writer, owner| {
            let transcript = DocIR::Transcript(Transcript {
                segments: notes.transcript(),
            });
            let request = IngestContentRequest {
                source_type: "meeting".into(),
                title: notes.meeting.title.clone(),
                text: transcript
                    .as_transcript()
                    .map(Transcript::text)
                    .unwrap_or_default(),
                node_type: Some("Audio".into()),
                source_uri: Some(format!("meeting:{}", notes.meeting.id)),
                owner: notes.meeting.owner.clone(),
                workspace_id: notes.meeting.workspace_id.clone(),
                visibility: notes.meeting.visibility.clone(),
                captured_at: Some(notes.meeting.started_at.clone()),
                chunks: transcript
                    .as_transcript()
                    .map(transcript_chunks)
                    .unwrap_or_default(),
                ..IngestContentRequest::default()
            };
            let source = writer.ingest_content(&request)?.node_id;
            notes.meeting.source_node = Some(source.clone());
            let mut batch = notes.graph();
            for mutation in &mut batch.mutations {
                if let GraphMutation::UpsertNode { node } = mutation {
                    if node.node_type == "ActionItem" {
                        node.metadata.insert("status".into(), json!("open"));
                    }
                }
            }
            writer
                .commit(&batch)
                .map_err(|error| CoreError::Runtime(error.to_string()))?;
            writer.close_meeting(owner, &notes.meeting.id, Some(&source))?;
            Ok(json!({
                "meeting": notes.node_id(), "source": source, "actions": notes.actions.len(),
            }))
        })
        .await
    }
}

fn shown(record: &MeetingRecord) -> Value {
    json!({
        "id": record.id, "title": record.title, "started_at": record.started_at,
        "ended": record.ended, "in_graph": record.source_node.is_some(),
        "segments": record.segments, "updated_at": record.updated_at,
    })
}

fn broken(error: String) -> Response {
    detail(StatusCode::BAD_REQUEST, &error)
}

fn unknown() -> Response {
    detail(StatusCode::NOT_FOUND, "there is no such meeting")
}

pub(super) async fn list(State(state): State<SpeechState>, person: Person) -> Response {
    let notebook = person.notebook(&state);
    match notebook.with(|writer, owner| writer.meetings(owner)).await {
        Ok(meetings) => {
            let meetings: Vec<Value> = meetings.iter().map(shown).collect();
            Json(json!({ "meetings": meetings })).into_response()
        }
        Err(error) => broken(error),
    }
}

pub(super) async fn read(
    State(state): State<SpeechState>,
    person: Person,
    Path(id): Path<String>,
) -> Response {
    match person.notebook(&state).notes(&id).await {
        Ok(Some((record, notes))) => Json(json!({
            "meeting": shown(&record), "segments": notes.segments, "actions": notes.actions,
        }))
        .into_response(),
        Ok(None) => unknown(),
        Err(error) => broken(error),
    }
}

pub(super) async fn remove(
    State(state): State<SpeechState>,
    person: Person,
    Path(id): Path<String>,
) -> Response {
    let notebook = person.notebook(&state);
    let removed = notebook.with(move |writer, owner| writer.delete_meeting(owner, &id));
    match removed.await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => unknown(),
        Err(error) => broken(error),
    }
}

/// The actions that the person takes. The others are left out.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirm {
    actions: Vec<String>,
}

pub(super) async fn confirm(
    State(state): State<SpeechState>,
    person: Person,
    Path(id): Path<String>,
    Json(body): Json<Confirm>,
) -> Response {
    if let Err(revoked) = person.access.check() {
        return detail(StatusCode::FORBIDDEN, revoked.as_str());
    }
    let notebook = person.notebook(&state);
    let notes = match notebook.notes(&id).await {
        Ok(Some((_, notes))) if notes.segments.is_empty() => {
            return broken("nothing was said in this meeting".into())
        }
        Ok(Some((_, notes))) => notes,
        Ok(None) => return unknown(),
        Err(error) => return broken(error),
    };
    match notebook.confirm(notes, body.actions).await {
        Ok(written) => Json(written).into_response(),
        Err(error) => broken(error),
    }
}
