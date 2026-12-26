//! What a document that the agent makes rests on, and where the agent finds it.

use std::collections::BTreeMap;

use lattice_base::runtime::sha256_text;
use lattice_text::numeric::parse_numbers;
use serde_json::{json, Map, Value};

use super::formats::DocumentFormats;
use super::host::CallScope;
use super::native_readonly::read_document;
use super::sandbox::{ToolError, Workspace};

const FOUND: usize = 5;
const PREVIEW_CHARS: usize = 300;
const REVISION_CHARS: usize = 24;
const PERCENT: [&str; 4] = ["%", "％", "퍼센트", "percent"];

/// A source as it is now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceText {
    pub id: String,
    /// Names the version that was read.
    pub revision: String,
    pub title: String,
    pub text: String,
}

/// One place of a document and the source it rests on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceUse {
    pub place: String,
    pub id: String,
    pub revision: String,
    pub quote: String,
}

/// The knowledge that the host lends to documents.
pub trait SourceBook: std::fmt::Debug + Send + Sync {
    /// The sources that match a question best, without any that the caller may not read.
    fn find(&self, query: &str, limit: usize, scope: &CallScope)
        -> Result<Vec<SourceText>, String>;

    /// The source with this id, or nothing when there is none that the caller may read.
    fn read(&self, id: &str, scope: &CallScope) -> Result<Option<SourceText>, String>;

    /// Records what the file at `path` rests on, in place of what was recorded before.
    fn bind(
        &self,
        path: &str,
        title: &str,
        uses: &[SourceUse],
        scope: &CallScope,
    ) -> Result<(), String>;
}

/// The sources as `knowledge_search` lists them.
pub(crate) fn listing(
    book: &dyn SourceBook,
    query: &str,
    scope: &CallScope,
) -> Result<Value, ToolError> {
    let found = book.find(query, FOUND, scope).map_err(ToolError::tool)?;
    Ok(found
        .into_iter()
        .map(|source| {
            json!({
                "id": source.id,
                "title": source.title,
                "preview": source.text.chars().take(PREVIEW_CHARS).collect::<String>(),
            })
        })
        .collect())
}

/// A source that a place of a document names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cited {
    pub id: String,
    pub quote: String,
}

/// All that the document tools need to check what a document says.
#[derive(Clone, Copy)]
pub struct Lender<'a> {
    pub workspace: &'a Workspace,
    pub formats: Option<&'a dyn DocumentFormats>,
    pub book: Option<&'a dyn SourceBook>,
    pub scope: &'a CallScope,
    /// The role of the person that the document is made for.
    pub role: &'a str,
}

impl Lender<'_> {
    /// Refuses a source that this person could not open with `tool` either.
    fn may_use(&self, tool: &str) -> Result<(), ToolError> {
        let caller = lattice_auth::org::ToolCaller {
            email: self.scope.user_email.as_deref(),
            role: self.role,
        };
        lattice_auth::org::refuse_tool(tool, caller).map_err(ToolError::tool)
    }
}

/// A number of a text. A share is not the same claim as a count.
#[derive(Debug, Clone, PartialEq)]
struct Figure {
    /// As the text writes it.
    written: String,
    value: String,
    percent: bool,
}

impl Figure {
    fn all(text: &str) -> Vec<Self> {
        parse_numbers(text)
            .iter()
            .map(|mention| {
                let after = text[mention.end..].trim_start();
                let unit = PERCENT.iter().find(|unit| after.starts_with(**unit));
                let number = &text[mention.start..mention.end];
                Self {
                    written: unit.map_or_else(|| number.into(), |unit| format!("{number}{unit}")),
                    value: mention.value.to_string(),
                    percent: unit.is_some(),
                }
            })
            .collect()
    }

    /// The digits without the unit that multiplies them, as in the 1.5 of 1.5억.
    fn digits(&self) -> Option<f64> {
        let digits: String = self
            .written
            .chars()
            .take_while(|c| c.is_ascii_digit() || matches!(c, '-' | '.' | ','))
            .filter(|c| *c != ',')
            .collect();
        digits.parse().ok()
    }
}

struct Known {
    source: SourceText,
    /// Whether the graph holds it, so that its changes can be followed.
    followed: bool,
    figures: Vec<Figure>,
}

/// The sources that one document uses, each read once.
pub(crate) struct Sources<'a> {
    lender: Lender<'a>,
    known: BTreeMap<String, Known>,
    uses: Vec<SourceUse>,
}

fn squeezed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The entries of a `sources` field: an id, or an object with an id and the words that matter.
pub(crate) fn cited(value: Option<&Value>) -> Result<Vec<Cited>, ToolError> {
    let listed = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(text)) if text.trim_start().starts_with('[') => {
            serde_json::from_str(text)
                .map_err(|error| ToolError::tool(format!("sources is not valid JSON: {error}")))?
        }
        Some(one) => vec![one.clone()],
    };
    listed
        .iter()
        .map(|item| {
            let field = |names: &[&str]| {
                names
                    .iter()
                    .find_map(|name| item.get(name).and_then(Value::as_str))
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            };
            let (id, quote) = match item {
                Value::String(id) => (id.trim().to_string(), String::new()),
                _ => (field(&["id", "node_id", "path"]), field(&["quote"])),
            };
            if id.is_empty() {
                return Err(ToolError::tool(
                    "Each source needs the id of a knowledge item or the path of a workspace file.",
                ));
            }
            Ok(Cited { id, quote })
        })
        .collect()
}

impl<'a> Sources<'a> {
    pub(crate) fn new(lender: Lender<'a>) -> Self {
        Self {
            lender,
            known: BTreeMap::new(),
            uses: Vec::new(),
        }
    }

    fn file(&self, path: &str) -> Result<Option<SourceText>, ToolError> {
        let workspace = self.lender.workspace;
        self.lender.may_use("read_document")?;
        let Some(target) = workspace.resolve(path).ok().filter(|at| at.is_file()) else {
            return Ok(None);
        };
        let args = Map::from_iter([("path".to_string(), json!(target.display().to_string()))]);
        let read = read_document(workspace, self.lender.formats, &args)?;
        let Some(text) = read.get("text").and_then(Value::as_str) else {
            return Err(ToolError::tool(format!("{path} has no text to rest on.")));
        };
        let id = workspace.relative(&target);
        Ok(Some(SourceText {
            revision: sha256_text(text).chars().take(REVISION_CHARS).collect(),
            title: id.rsplit('/').next().unwrap_or(&id).to_string(),
            id,
            text: text.to_string(),
        }))
    }

    /// Reads a source once. One that does not exist fails the document, because a claim with a
    /// made-up source is worse than a claim with none.
    fn known(&mut self, id: &str) -> Result<&Known, ToolError> {
        if !self.known.contains_key(id) {
            let held = match self.lender.book {
                Some(book) => {
                    self.lender.may_use("knowledge_search")?;
                    book.read(id, self.lender.scope).map_err(ToolError::tool)?
                }
                None => None,
            };
            let followed = held.is_some();
            let source = match held {
                Some(source) => source,
                None => self.file(id)?.ok_or_else(|| {
                    ToolError::tool(format!(
                        "There is no source '{id}'. Use an id from knowledge_search or the path of \
                         a workspace file."
                    ))
                })?,
            };
            let figures = Figure::all(&format!("{}\n{}", source.title, source.text));
            self.known.insert(
                id.to_string(),
                Known {
                    source,
                    followed,
                    figures,
                },
            );
        }
        self.known
            .get(id)
            .ok_or_else(|| ToolError::tool(format!("There is no source '{id}'.")))
    }

    /// Checks that each source exists and holds its quote.
    pub(crate) fn check(
        &mut self,
        cited: &[Cited],
    ) -> Result<Vec<lattice_render::deck::DeckSource>, ToolError> {
        cited
            .iter()
            .map(|cited| {
                let source = &self.known(&cited.id)?.source;
                if !squeezed(&source.text).contains(&squeezed(&cited.quote)) {
                    return Err(ToolError::tool(format!(
                        "'{}' does not say: {}",
                        cited.id, cited.quote
                    )));
                }
                Ok(lattice_render::deck::DeckSource {
                    id: source.id.clone(),
                    revision: source.revision.clone(),
                    title: source.title.clone(),
                    quote: cited.quote.clone(),
                })
            })
            .collect()
    }

    fn figures<'s>(&'s self, cited: &'s [Cited]) -> impl Iterator<Item = &'s Figure> {
        cited
            .iter()
            .filter_map(|cited| self.known.get(&cited.id))
            .flat_map(|known| &known.figures)
    }

    /// The numbers of a text that none of these sources holds, as the text writes them.
    pub(crate) fn unconfirmed(&self, text: &str, cited: &[Cited]) -> Vec<String> {
        let mut open: Vec<String> = Vec::new();
        for said in Figure::all(text) {
            let held = self
                .figures(cited)
                .any(|held| held.value == said.value && held.percent == said.percent);
            if !held && !open.contains(&said.written) {
                open.push(said.written);
            }
        }
        open
    }

    /// Whether a source holds this value, as a number or as the digits before a unit.
    pub(crate) fn holds_value(&self, value: f64, cited: &[Cited]) -> bool {
        self.figures(cited)
            .any(|held| held.value.parse() == Ok(value) || held.digits() == Some(value))
    }

    /// Notes that a place of the document rests on these sources.
    pub(crate) fn note(&mut self, place: &str, cited: &[Cited]) {
        for cited in cited {
            let Some(known) = self.known.get(&cited.id).filter(|known| known.followed) else {
                continue;
            };
            self.uses.push(SourceUse {
                place: place.to_string(),
                id: known.source.id.clone(),
                revision: known.source.revision.clone(),
                quote: cited.quote.clone(),
            });
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.known.len()
    }

    /// Records the uses, so that a change of a source warns about this file.
    pub(crate) fn bind(&self, path: &str, title: &str) -> Result<(), ToolError> {
        match self.lender.book {
            Some(book) => book
                .bind(path, title, &self.uses, self.lender.scope)
                .map_err(ToolError::tool),
            None => Ok(()),
        }
    }
}
