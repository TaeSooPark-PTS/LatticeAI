//! One conversation: what was asked, and the answer as it arrives.

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use lattice_egress::Method;
use serde_json::{json, Value};

use crate::gateway::{Answer, Gateway, GatewayError};
use crate::sse::Frame;

const CHAT: &str = "/chat";
const RESUME: &str = "/agent/resume";

/// Something that the host said while it answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Words(String),
    /// The final text, instead of all words so far.
    Whole(String),
    Approval(Approval),
    /// What went wrong, in the words of the host.
    Trouble(String),
    Done,
}

/// Reads the frames of a `/chat` stream. Words that came together stay together.
pub fn read(frames: &[Frame]) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for frame in frames {
        if frame.data == "[DONE]" {
            pieces.push(Piece::Done);
            break;
        }
        let data = frame.json();
        let kind = match frame.event.as_str() {
            "message" => data["type"].as_str().unwrap_or_default(),
            event => event,
        };
        match kind {
            "hybrid_done" => {
                if let Some(answer) = text(&data["answer"]) {
                    pieces.push(Piece::Whole(answer));
                }
            }
            "" | "error" => message(&data, kind == "error", &mut pieces),
            _ => {}
        }
    }
    pieces
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .map(Into::into)
}

fn message(data: &Value, failed: bool, pieces: &mut Vec<Piece>) {
    if let Some(words) = text(&data["chunk"]).or_else(|| text(&data["text"])) {
        if let Some(Piece::Words(before)) = pieces.last_mut() {
            before.push_str(&words);
        } else {
            pieces.push(Piece::Words(words));
        }
    }
    if let Some(approval) = Approval::read(&data["agent"]) {
        pieces.push(Piece::Approval(approval));
    }
    let error = [&data["error"], &data["detail"], &data["error"]["detail"]];
    if let Some(error) = error.into_iter().find_map(text) {
        pieces.push(Piece::Trouble(error));
    } else if failed {
        pieces.push(Piece::Trouble(String::new()));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Waiting,
    /// The host works on the answer of the person.
    Sent,
    Approved,
    Declined,
    /// The host does not know the plan any more.
    Expired,
}

/// A plan of the agent that a person has to allow.
#[derive(Clone, PartialEq, Eq)]
pub struct Approval {
    run: String,
    token: String,
    pub summary: String,
    /// What the plan would do, one line for each step.
    pub steps: Vec<String>,
    pub decision: Decision,
}

impl fmt::Debug for Approval {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Approval")
            .field("run", &self.run)
            .field("decision", &self.decision)
            .finish_non_exhaustive()
    }
}

impl Approval {
    fn read(agent: &Value) -> Option<Self> {
        if agent["status"] != "awaiting_approval" {
            return None;
        }
        let approval = &agent["approval"];
        let steps = agent["plan"]["steps"].as_array();
        Some(Self {
            run: text(&agent["run_id"])?,
            token: text(&approval["token"])?,
            summary: text(&approval["plan_summary"]).unwrap_or_default(),
            steps: steps.into_iter().flatten().filter_map(step).collect(),
            decision: Decision::Waiting,
        })
    }

    /// Tells the host what the person decided.
    pub async fn answer(self, gateway: &Gateway, approve: bool) -> Result<Resumed, GatewayError> {
        let body = json!({
            "run_id": self.run, "approval_token": self.token, "approve": approve,
        });
        match gateway.work(Method::POST, RESUME, Some(&body)).await {
            Ok(result) if result["status"] == "cancelled" => Ok(Resumed::Declined),
            Ok(result) => Ok(Resumed::Finished {
                text: text(&result["response"]),
                next: Self::read(&result),
            }),
            Err(GatewayError::Refused(refusal)) if matches!(refusal.status, 404 | 410) => {
                Ok(Resumed::Expired)
            }
            Err(error) => Err(error),
        }
    }
}

/// One step of a plan. What a file would contain is left out, as in Web Studio.
fn step(step: &Value) -> Option<String> {
    let mut line = text(&step["action"])?;
    for (name, value) in step["args"].as_object().into_iter().flatten() {
        let value = match value {
            _ if name == "content" => "…".to_owned(),
            Value::String(value) => value.clone(),
            other => other.to_string(),
        };
        line.push_str(&format!(" {name}={value}"));
    }
    Some(line)
}

/// How a run went on after a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resumed {
    Finished {
        text: Option<String>,
        next: Option<Approval>,
    },
    Declined,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Author {
    Person,
    Lattice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub author: Author,
    pub text: String,
    /// Why the answer is missing or not whole.
    pub trouble: Option<String>,
    pub approval: Option<Approval>,
}

impl Turn {
    fn new(author: Author, text: String) -> Self {
        Self {
            author,
            text,
            trouble: None,
            approval: None,
        }
    }
}

/// An answer on its way. Dropping it stops the host there.
pub struct Reply {
    answer: Answer,
    done: bool,
}

impl Reply {
    pub async fn ask(gateway: &Gateway, question: &Value) -> Result<Self, GatewayError> {
        let answer = gateway.open(CHAT, question).await?;
        Ok(Self {
            answer,
            done: false,
        })
    }

    /// What the host said next, or nothing after the end of the answer.
    pub async fn next(&mut self) -> Result<Option<Vec<Piece>>, GatewayError> {
        while !self.done {
            let Some(frames) = self.answer.next().await? else {
                return Err(GatewayError::Interrupted);
            };
            let pieces = read(&frames);
            self.done = pieces.contains(&Piece::Done);
            if !pieces.is_empty() {
                return Ok(Some(pieces));
            }
        }
        Ok(None)
    }
}

/// The conversation on the screen.
#[derive(Debug, Default)]
pub struct Talk {
    id: Option<String>,
    pub turns: Vec<Turn>,
    answering: bool,
}

impl Talk {
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub fn is_answering(&self) -> bool {
        self.answering
    }

    /// Adds a question and returns what the host needs to answer it.
    pub fn begin(&mut self, question: &str, spoken: bool) -> Value {
        let id = self.id.get_or_insert_with(|| {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            format!("brain-{}", now.unwrap_or_default().as_millis())
        });
        let source = if spoken { "voice" } else { "desktop" };
        let body = json!({
            "message": question, "conversation_id": id, "stream": true, "source": source,
        });
        self.turns
            .push(Turn::new(Author::Person, question.to_owned()));
        self.turns.push(Turn::new(Author::Lattice, String::new()));
        self.answering = true;
        body
    }

    /// Adds to the answer. What arrives after its end is left out.
    pub fn hear(&mut self, pieces: Vec<Piece>) {
        let answering = self.answering;
        let Some(turn) = self.turns.last_mut().filter(|_| answering) else {
            return;
        };
        for piece in pieces {
            match piece {
                Piece::Words(words) => turn.text.push_str(&words),
                Piece::Whole(text) => turn.text = text,
                Piece::Approval(approval) => turn.approval = Some(approval),
                Piece::Trouble(trouble) => turn.trouble = Some(trouble),
                Piece::Done => {}
            }
        }
    }

    /// Ends the answer, and says what is wrong with it if the host did not.
    pub fn end(&mut self, trouble: Option<String>) {
        let answering = std::mem::take(&mut self.answering);
        if let Some(turn) = self.turns.last_mut().filter(|_| answering) {
            turn.trouble = turn.trouble.take().or(trouble);
        }
    }

    pub fn last_answer(&self) -> Option<&str> {
        let last = self.turns.last()?;
        (last.author == Author::Lattice && last.trouble.is_none()).then_some(last.text.as_str())
    }

    /// Takes the plan of a turn to send a decision. Each plan is decided once at a time.
    pub fn decide(&mut self, at: usize) -> Option<Approval> {
        let approval = self.turns.get_mut(at)?.approval.as_mut()?;
        if approval.decision != Decision::Waiting {
            return None;
        }
        approval.decision = Decision::Sent;
        Some(approval.clone())
    }

    /// Shows how the run of a turn went on. After an error the person may decide again.
    pub fn decided(&mut self, at: usize, result: Result<Resumed, Option<String>>) {
        let Some(turn) = self.turns.get_mut(at) else {
            return;
        };
        turn.trouble = None;
        let decision = match result {
            Ok(Resumed::Finished { text, next }) => {
                if let Some(text) = text {
                    turn.text = text;
                }
                if next.is_some() {
                    turn.approval = next;
                    return;
                }
                Decision::Approved
            }
            Ok(Resumed::Declined) => Decision::Declined,
            Ok(Resumed::Expired) => Decision::Expired,
            Err(trouble) => {
                turn.trouble = trouble;
                Decision::Waiting
            }
        };
        if let Some(approval) = &mut turn.approval {
            approval.decision = decision;
        }
    }
}

#[cfg(test)]
mod tests;
