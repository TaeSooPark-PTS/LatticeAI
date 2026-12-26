//! Lends the knowledge graph to the documents that the agent makes.

use lattice_agent::tools::sources::{SourceBook, SourceText, SourceUse};
use lattice_agent::tools::CallScope;
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::references::{source_now, ReferenceAsk, FILE};
use lattice_graph_store::graph_write::spatial::Partition;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_graph_store::workspace_scope;
use lattice_search::keyword::KeywordRanking;
use lattice_search::service::keyword_search_ranked;

const PERSONAL: &str = "personal";
/// How many matches are read for each one that is wanted, since some hold no text.
const SPARE: usize = 3;

#[derive(Clone)]
pub struct GraphSources(pub GraphWriter);

impl std::fmt::Debug for GraphSources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GraphSources")
    }
}

fn partition(scope: &CallScope) -> Partition {
    let named = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    Partition {
        owner: named(&scope.user_email).unwrap_or_default(),
        workspace: named(&scope.workspace_id).unwrap_or_else(|| PERSONAL.into()),
    }
}

impl GraphSources {
    fn looked_up<T>(
        &self,
        read: impl FnOnce(&rusqlite::Connection) -> Result<T, CoreError>,
    ) -> Result<T, String> {
        self.0
            .store()
            .with_read_conn(read)
            .map_err(|error| format!("the knowledge could not be read: {error}"))
    }
}

impl SourceBook for GraphSources {
    fn find(
        &self,
        query: &str,
        limit: usize,
        scope: &CallScope,
    ) -> Result<Vec<SourceText>, String> {
        let reader = partition(scope);
        let within = lattice_search::service::Scope {
            allowed_workspaces: workspace_scope(Some(&reader.workspace), Some(&reader.owner)),
            include_legacy_global: reader.workspace == PERSONAL,
        };
        self.looked_up(|conn| {
            let wanted = i64::try_from(limit * SPARE).unwrap_or(i64::MAX);
            let found =
                keyword_search_ranked(conn, query, wanted, &within, KeywordRanking::default())?;
            let mut sources = Vec::new();
            for item in found["matches"].as_array().into_iter().flatten() {
                let id = item["id"].as_str().unwrap_or_default();
                let Some(now) = source_now(conn, &reader, id)? else {
                    continue;
                };
                if !now.text.trim().is_empty() && sources.len() < limit {
                    sources.push(text_of(id, now));
                }
            }
            Ok(sources)
        })
    }

    fn read(&self, id: &str, scope: &CallScope) -> Result<Option<SourceText>, String> {
        let reader = partition(scope);
        let now = self.looked_up(|conn| source_now(conn, &reader, id))?;
        Ok(now.map(|now| text_of(id, now)))
    }

    fn bind(
        &self,
        path: &str,
        title: &str,
        uses: &[SourceUse],
        scope: &CallScope,
    ) -> Result<(), String> {
        let owner = partition(scope);
        let asks: Vec<ReferenceAsk> = uses
            .iter()
            .map(|used| ReferenceAsk {
                place: used.place.clone(),
                source_id: used.id.clone(),
                revision: used.revision.clone(),
                quote: used.quote.clone(),
                ..ReferenceAsk::default()
            })
            .collect();
        let kept = if asks.is_empty() {
            self.0.release_references(&owner, FILE, path).map(|_| ())
        } else {
            self.0.bind_references(&owner, FILE, path, title, &asks)
        };
        kept.map_err(|error| format!("the sources of {path} were not recorded: {error}"))
    }
}

fn text_of(id: &str, now: lattice_graph_store::graph_write::references::SourceNow) -> SourceText {
    SourceText {
        id: id.to_string(),
        revision: now.revision,
        title: now.title,
        text: now.text,
    }
}
