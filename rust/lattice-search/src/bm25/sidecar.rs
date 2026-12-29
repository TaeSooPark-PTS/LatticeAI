use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};

use lattice_base::store::CoreError;
use lattice_graph_store::bm25_stats::{
    compute_node_bm25_stats_from_row, extract_doc_field_strings, load_bm25_node_stats,
    NodeBm25Stats,
};
use lattice_graph_store::NodeRow;
use lattice_knowledge::intern::{Symbol, SymbolTable};
use rusqlite::Connection;

use crate::service::Scope;

use super::scoring::{
    extract_meta_from_json, load_scoped_corpus_records, CorpusLoadOptions,
    KnowledgeLifecycleStatus, ScopedNodeRecord,
};

const MAX_CACHED_EDGES: usize = 50_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostingEntry {
    pub doc_idx: usize,
    pub node_id: String,
    pub tf_title: usize,
    pub tf_tags: usize,
    pub tf_body: usize,
    pub tf_meta: usize,
}

#[derive(Debug, Clone)]
pub struct CachedEdge {
    pub src: String,
    pub dst: String,
    pub rel: String,
    pub weight: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EdgeColumnLayout {
    pub src_col: &'static str,
    pub dst_col: &'static str,
    pub rel_col: &'static str,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SidecarCacheStats {
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub incremental_updates: u64,
    pub tokenized_nodes: u64,
    pub sidecar_table_hits: u64,
    pub subword_computed_nodes: u64,
    pub total_docs: usize,
    pub unique_terms: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SyncToken {
    conn_addr: usize,
    data_version: i64,
    schema_version: i64,
    total_changes: i64,
    max_rows: i64,
    include_historical: bool,
}

#[derive(Debug, Clone)]
pub struct SidecarDoc {
    pub node: NodeRow,
    pub updated_at: String,
    pub content_hash: u64,
    pub lifecycle_status: KnowledgeLifecycleStatus,
    pub importance_score: Option<f64>,
    pub visibility: Option<String>,
    pub dl_title: usize,
    pub dl_tags: usize,
    pub dl_body: usize,
    pub dl_meta: usize,
    pub tf_title: BTreeMap<String, usize>,
    pub tf_tags: BTreeMap<String, usize>,
    pub tf_body: BTreeMap<String, usize>,
    pub tf_meta: BTreeMap<String, usize>,
    pub title_lower: String,
    pub tags_headings_lower: String,
    pub body_lower: String,
    pub wikilinks: Vec<String>,
    pub tags: Vec<String>,
    pub title_norm: String,
    pub(crate) all_term_ids: Vec<Symbol>,
    subword_embedding: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Default)]
pub struct Bm25SidecarIndex {
    docs: Vec<Option<SidecarDoc>>,
    free_slots: Vec<usize>,
    id_to_idx: HashMap<String, usize>,
    total_dl_title: usize,
    total_dl_tags: usize,
    total_dl_body: usize,
    total_dl_meta: usize,
    active_docs: usize,
    avgdl_title: f64,
    avgdl_tags: f64,
    avgdl_body: f64,
    avgdl_meta: f64,
    pub(crate) term_symbols: SymbolTable,
    pub(crate) postings: Vec<TermPostings>,
    pub(crate) df: Vec<usize>,
    active_unique_terms: usize,
    title_to_doc_idxs: HashMap<String, Vec<usize>>,
    wikilink_to_doc_idxs: HashMap<String, Vec<usize>>,
    tag_to_doc_idxs: HashMap<String, Vec<usize>>,
    edges: Vec<CachedEdge>,
    pub(crate) edge_nodes: SymbolTable,
    pub(crate) edge_csr_offsets: Box<[u32]>,
    pub(crate) edge_csr_indices: Box<[u32]>,
    edges_too_large: bool,
    edges_sync_token: Option<SyncToken>,
    edge_layout: Option<EdgeColumnLayout>,
    last_sync_token: Option<SyncToken>,
    applied_seq: i64,
    ranks: super::changes::Ranks,
    lineage: String,
    scope: Option<Scope>,
    pub(crate) stats: SidecarCacheStats,
}

fn node_content_hash(row: &NodeRow) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    row.id.hash(&mut hasher);
    row.node_type.hash(&mut hasher);
    row.title.hash(&mut hasher);
    row.summary.hash(&mut hasher);
    row.metadata_json.hash(&mut hasher);
    row.updated_at.hash(&mut hasher);
    hasher.finish()
}

fn build_sidecar_doc(
    row: &NodeRow,
    precomputed: Option<NodeBm25Stats>,
    scoped_meta: Option<(KnowledgeLifecycleStatus, Option<f64>, Option<String>)>,
) -> (SidecarDoc, Vec<String>, bool) {
    let updated_at = row.updated_at.clone().unwrap_or_default();
    let content_hash = node_content_hash(row);
    let (lifecycle_status, importance_score, visibility) =
        scoped_meta.unwrap_or_else(|| extract_meta_from_json(row.metadata_json.as_deref()));

    let (stats, fields, used_table) = match precomputed {
        Some(st) if st.updated_at == updated_at => {
            let fields = extract_doc_field_strings(
                row.node_type.as_deref(),
                row.title.as_deref(),
                row.summary.as_deref(),
                row.metadata_json.as_deref(),
            );
            (st, fields, true)
        }
        _ => {
            let (st, fields) = compute_node_bm25_stats_from_row(row);
            (st, fields, false)
        }
    };

    let mut term_set: HashSet<&str> = HashSet::new();
    for k in stats.payload.tf_title.keys() {
        term_set.insert(k.as_str());
    }
    for k in stats.payload.tf_tags.keys() {
        term_set.insert(k.as_str());
    }
    for k in stats.payload.tf_body.keys() {
        term_set.insert(k.as_str());
    }
    for k in stats.payload.tf_meta.keys() {
        term_set.insert(k.as_str());
    }
    let raw_terms: Vec<String> = term_set.into_iter().map(str::to_string).collect();

    let title_lower = fields.title_str.to_lowercase();
    let title_norm = title_lower.trim().to_string();

    let doc = SidecarDoc {
        node: row.clone(),
        updated_at,
        content_hash,
        lifecycle_status,
        importance_score,
        visibility,
        dl_title: stats.dl_title.max(1),
        dl_tags: stats.dl_tags.max(1),
        dl_body: stats.dl_body.max(1),
        dl_meta: stats.dl_meta.max(1),
        tf_title: stats.payload.tf_title,
        tf_tags: stats.payload.tf_tags,
        tf_body: stats.payload.tf_body,
        tf_meta: stats.payload.tf_meta,
        title_lower,
        tags_headings_lower: fields.tags_headings_str.to_lowercase(),
        body_lower: fields.body_str.to_lowercase(),
        wikilinks: stats.payload.wikilinks,
        tags: stats.payload.tags,
        title_norm,
        all_term_ids: Vec::with_capacity(raw_terms.len()),
        subword_embedding: None,
    };
    (doc, raw_terms, used_table)
}

fn remove_idx_from_map(map: &mut HashMap<String, Vec<usize>>, key: &str, doc_idx: usize) {
    if key.is_empty() {
        return;
    }
    let empty_now = if let Some(list) = map.get_mut(key) {
        list.retain(|&idx| idx != doc_idx);
        list.is_empty()
    } else {
        false
    };
    if empty_now {
        map.remove(key);
    }
}

fn conn_sync_token(
    conn: &Connection,
    max_rows: i64,
    include_historical: bool,
) -> Result<SyncToken, CoreError> {
    let data_version: i64 = conn
        .query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap_or(0);
    let schema_version: i64 = conn
        .query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap_or(0);
    let total_changes: i64 = conn
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap_or(0);
    Ok(SyncToken {
        conn_addr: std::ptr::from_ref(conn) as usize,
        data_version,
        schema_version,
        total_changes,
        max_rows,
        include_historical,
    })
}

pub fn detect_edge_columns(conn: &Connection) -> Option<EdgeColumnLayout> {
    let mut stmt = conn.prepare("PRAGMA table_info(edges)").ok()?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .ok()?
        .filter_map(Result::ok)
        .collect();
    if cols.is_empty() {
        return None;
    }
    if cols.iter().any(|c| c == "from_node") {
        Some(EdgeColumnLayout {
            src_col: "from_node",
            dst_col: "to_node",
            rel_col: "type",
        })
    } else if cols.iter().any(|c| c == "source_id") {
        Some(EdgeColumnLayout {
            src_col: "source_id",
            dst_col: "target_id",
            rel_col: "relation_type",
        })
    } else if cols.iter().any(|c| c == "source") {
        Some(EdgeColumnLayout {
            src_col: "source",
            dst_col: "target",
            rel_col: "type",
        })
    } else {
        None
    }
}

impl Bm25SidecarIndex {
    pub fn new() -> Self {
        Self {
            avgdl_title: 1.0,
            avgdl_tags: 1.0,
            avgdl_body: 1.0,
            avgdl_meta: 1.0,
            ..Self::default()
        }
    }

    pub fn from_corpus(rows: &[NodeRow]) -> Self {
        let mut idx = Self::new();
        idx.sync_from_nodes(rows, None);
        idx
    }

    pub fn field_lengths(&self, node_id: &str) -> Option<(usize, usize, usize, usize)> {
        let &doc_idx = self.id_to_idx.get(node_id)?;
        let doc = self.docs.get(doc_idx)?.as_ref()?;
        Some((doc.dl_title, doc.dl_tags, doc.dl_body, doc.dl_meta))
    }

    #[allow(clippy::type_complexity)]
    pub fn term_freqs(
        &self,
        node_id: &str,
    ) -> Option<(
        &BTreeMap<String, usize>,
        &BTreeMap<String, usize>,
        &BTreeMap<String, usize>,
        &BTreeMap<String, usize>,
    )> {
        let &doc_idx = self.id_to_idx.get(node_id)?;
        let doc = self.docs.get(doc_idx)?.as_ref()?;
        Some((&doc.tf_title, &doc.tf_tags, &doc.tf_body, &doc.tf_meta))
    }

    pub fn term_id(&self, term: &str) -> Option<Symbol> {
        self.term_symbols.get(term)
    }

    pub fn doc_freq(&self, term: &str) -> usize {
        self.term_symbols
            .get(term)
            .and_then(|sym| self.df.get(sym.as_usize()).copied())
            .unwrap_or(0)
    }

    pub fn avgdl(&self) -> (f64, f64, f64, f64) {
        (
            self.avgdl_title,
            self.avgdl_tags,
            self.avgdl_body,
            self.avgdl_meta,
        )
    }

    pub fn postings_by_id(&self, sym: Symbol) -> &[PostingEntry] {
        self.postings
            .get(sym.as_usize())
            .map(|list| {
                list.export
                    .get_or_init(|| {
                        list.rows
                            .iter()
                            .filter_map(|p| {
                                Some(PostingEntry {
                                    node_id: self.doc_at(p.doc_idx)?.node.id.clone(),
                                    doc_idx: p.doc_idx,
                                    tf_title: p.tf_title,
                                    tf_tags: p.tf_tags,
                                    tf_body: p.tf_body,
                                    tf_meta: p.tf_meta,
                                })
                            })
                            .collect()
                    })
                    .as_slice()
            })
            .unwrap_or(&[])
    }

    pub fn postings(&self, term: &str) -> &[PostingEntry] {
        self.term_symbols
            .get(term)
            .map(|sym| self.postings_by_id(sym))
            .unwrap_or(&[])
    }

    pub fn get_doc(&self, node_id: &str) -> Option<&SidecarDoc> {
        let &doc_idx = self.id_to_idx.get(node_id)?;
        self.docs.get(doc_idx)?.as_ref()
    }

    pub(crate) fn doc_at(&self, doc_idx: usize) -> Option<&SidecarDoc> {
        self.docs.get(doc_idx)?.as_ref()
    }

    pub(crate) fn doc_idxs_by_title(&self, title_norm: &str) -> &[usize] {
        self.title_to_doc_idxs
            .get(title_norm)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(crate) fn doc_idxs_by_wikilink(&self, wikilink: &str) -> &[usize] {
        self.wikilink_to_doc_idxs
            .get(wikilink)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(crate) fn doc_idxs_by_tag(&self, tag: &str) -> &[usize] {
        self.tag_to_doc_idxs
            .get(tag)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(crate) fn cached_edge_indices_for(&self, node_id: &str) -> Option<&[u32]> {
        if self.edges_too_large {
            return None;
        }
        let sym = self.edge_nodes.get(node_id)?;
        let idx = sym.as_usize();
        let start = *self.edge_csr_offsets.get(idx)? as usize;
        let end = *self.edge_csr_offsets.get(idx + 1)? as usize;
        self.edge_csr_indices.get(start..end)
    }

    pub(crate) fn cached_edge(&self, idx: usize) -> Option<&CachedEdge> {
        self.edges.get(idx)
    }

    pub(crate) fn edge_layout(&self) -> Option<EdgeColumnLayout> {
        self.edge_layout
    }

    pub(crate) fn has_cached_edges(&self) -> bool {
        !self.edges_too_large && self.edges_sync_token.is_some()
    }

    pub fn cache_stats(&self) -> &SidecarCacheStats {
        &self.stats
    }

    pub fn doc_count(&self) -> usize {
        self.active_docs
    }

    pub(crate) fn is_synced_with(
        &self,
        conn: &Connection,
        max_rows: i64,
        include_historical: bool,
    ) -> bool {
        let Ok(token) = conn_sync_token(conn, max_rows, include_historical) else {
            return false;
        };
        self.last_sync_token.as_ref() == Some(&token)
    }

    pub(crate) fn edges_synced_with(&self, conn: &Connection) -> bool {
        let Ok(token) = conn_sync_token(conn, 0, false) else {
            return false;
        };
        self.edges_sync_token.as_ref() == Some(&token)
    }

    fn remove_doc_by_id(&mut self, node_id: &str) {
        let Some(doc_idx) = self.id_to_idx.remove(node_id) else {
            return;
        };
        let Some(doc) = self.docs[doc_idx].take() else {
            return;
        };
        self.free_slots.push(doc_idx);
        self.active_docs = self.active_docs.saturating_sub(1);
        self.total_dl_title = self.total_dl_title.saturating_sub(doc.dl_title);
        self.total_dl_tags = self.total_dl_tags.saturating_sub(doc.dl_tags);
        self.total_dl_body = self.total_dl_body.saturating_sub(doc.dl_body);
        self.total_dl_meta = self.total_dl_meta.saturating_sub(doc.dl_meta);

        remove_idx_from_map(&mut self.title_to_doc_idxs, &doc.title_norm, doc_idx);
        for wl in &doc.wikilinks {
            remove_idx_from_map(&mut self.wikilink_to_doc_idxs, wl, doc_idx);
        }
        for tg in &doc.tags {
            remove_idx_from_map(&mut self.tag_to_doc_idxs, tg, doc_idx);
        }

        for &sym in &doc.all_term_ids {
            let idx = sym.as_usize();
            if let Some(list) = self.postings.get_mut(idx) {
                list.export.take();
                list.rows.retain(|entry| entry.doc_idx != doc_idx);
            }
            if let Some(cnt) = self.df.get_mut(idx) {
                if *cnt > 0 {
                    *cnt -= 1;
                    if *cnt == 0 {
                        self.active_unique_terms = self.active_unique_terms.saturating_sub(1);
                    }
                }
            }
        }
    }

    fn insert_doc(&mut self, mut doc: SidecarDoc, raw_terms: Vec<String>) {
        if self.id_to_idx.contains_key(&doc.node.id) {
            self.remove_doc_by_id(&doc.node.id);
        }
        let doc_idx = match self.free_slots.pop() {
            Some(slot) => slot,
            None => {
                self.docs.push(None);
                self.docs.len() - 1
            }
        };

        self.active_docs += 1;
        self.total_dl_title += doc.dl_title;
        self.total_dl_tags += doc.dl_tags;
        self.total_dl_body += doc.dl_body;
        self.total_dl_meta += doc.dl_meta;

        if !doc.title_norm.is_empty() {
            self.title_to_doc_idxs
                .entry(doc.title_norm.clone())
                .or_default()
                .push(doc_idx);
        }
        for wl in &doc.wikilinks {
            self.wikilink_to_doc_idxs
                .entry(wl.clone())
                .or_default()
                .push(doc_idx);
        }
        for tg in &doc.tags {
            self.tag_to_doc_idxs
                .entry(tg.clone())
                .or_default()
                .push(doc_idx);
        }

        doc.all_term_ids.clear();
        doc.all_term_ids.reserve(raw_terms.len());
        for term in &raw_terms {
            let sym = self.term_symbols.intern(term);
            let idx = sym.as_usize();
            if idx >= self.postings.len() {
                self.postings.resize_with(idx + 1, TermPostings::default);
                self.df.resize(idx + 1, 0);
            }
            let entry = TermRow {
                doc_idx,
                tf_title: *doc.tf_title.get(term).unwrap_or(&0),
                tf_tags: *doc.tf_tags.get(term).unwrap_or(&0),
                tf_body: *doc.tf_body.get(term).unwrap_or(&0),
                tf_meta: *doc.tf_meta.get(term).unwrap_or(&0),
            };
            self.postings[idx].export.take();
            self.postings[idx].rows.push(entry);
            if self.df[idx] == 0 {
                self.active_unique_terms += 1;
            }
            self.df[idx] += 1;
            doc.all_term_ids.push(sym);
        }

        let node_id = doc.node.id.clone();
        self.docs[doc_idx] = Some(doc);
        self.id_to_idx.insert(node_id, doc_idx);
    }

    fn recompute_avgs(&mut self) {
        let n = (self.active_docs as f64).max(1.0);
        self.avgdl_title = (self.total_dl_title as f64 / n).max(1.0);
        self.avgdl_tags = (self.total_dl_tags as f64 / n).max(1.0);
        self.avgdl_body = (self.total_dl_body as f64 / n).max(1.0);
        self.avgdl_meta = (self.total_dl_meta as f64 / n).max(1.0);
        self.stats.total_docs = self.active_docs;
        self.stats.unique_terms = self.active_unique_terms;
    }

    pub fn sync_from_nodes(
        &mut self,
        rows: &[NodeRow],
        precomputed: Option<&HashMap<String, NodeBm25Stats>>,
    ) {
        let records: Vec<ScopedNodeRecord> = rows
            .iter()
            .map(|row| {
                let (lifecycle_status, importance_score, visibility) =
                    extract_meta_from_json(row.metadata_json.as_deref());
                ScopedNodeRecord {
                    node: row.clone(),
                    lifecycle_status,
                    importance_score,
                    visibility,
                }
            })
            .collect();
        self.sync_from_scoped_records(&records, precomputed);
    }

    pub fn sync_from_scoped_records(
        &mut self,
        records: &[ScopedNodeRecord],
        precomputed: Option<&HashMap<String, NodeBm25Stats>>,
    ) {
        self.sync_records(records, |id| precomputed.and_then(|m| m.get(id)).cloned());
    }

    fn sync_records(
        &mut self,
        records: &[ScopedNodeRecord],
        mut take_stats: impl FnMut(&str) -> Option<NodeBm25Stats>,
    ) {
        self.applied_seq = 0;
        self.last_sync_token = None;
        let incoming_ids: HashSet<&str> = records.iter().map(|r| r.node.id.as_str()).collect();
        let to_remove: Vec<String> = self
            .id_to_idx
            .keys()
            .filter(|id| !incoming_ids.contains(id.as_str()))
            .cloned()
            .collect();

        let mut changed = !to_remove.is_empty();
        for id in to_remove {
            self.remove_doc_by_id(&id);
            self.stats.incremental_updates += 1;
        }

        for rec in records {
            let row = &rec.node;
            let hash = node_content_hash(row);
            let updated_at = row.updated_at.as_deref().unwrap_or_default();
            let unchanged = self
                .id_to_idx
                .get(&row.id)
                .and_then(|&idx| self.docs.get(idx))
                .and_then(|opt| opt.as_ref())
                .is_some_and(|doc| {
                    doc.updated_at == updated_at
                        && doc.content_hash == hash
                        && doc.lifecycle_status == rec.lifecycle_status
                        && doc.importance_score == rec.importance_score
                        && doc.visibility == rec.visibility
                });
            if unchanged {
                continue;
            }
            changed = true;
            let pre = take_stats(&row.id);
            let (doc, raw_terms, used_table) = build_sidecar_doc(
                row,
                pre,
                Some((
                    rec.lifecycle_status,
                    rec.importance_score,
                    rec.visibility.clone(),
                )),
            );
            if used_table {
                self.stats.sidecar_table_hits += 1;
            } else {
                self.stats.tokenized_nodes += 1;
            }
            self.insert_doc(doc, raw_terms);
            self.stats.incremental_updates += 1;
        }

        if changed {
            self.recompute_avgs();
            if self.stats.cache_misses == 0 && self.stats.cache_hits == 0 {
                self.stats.cache_misses += 1;
            }
        } else {
            self.stats.cache_hits += 1;
        }
    }

    pub fn sync_from_conn_with_options(
        &mut self,
        conn: &Connection,
        scope: &Scope,
        max_rows: i64,
        include_historical: bool,
    ) -> Result<(), CoreError> {
        let transaction = if conn.is_autocommit() {
            Some(conn.unchecked_transaction()?)
        } else {
            None
        };
        let conn = transaction.as_deref().unwrap_or(conn);
        let token = conn_sync_token(conn, max_rows, include_historical)?;
        let same_scope = self.scope.as_ref() == Some(scope);
        if same_scope && self.last_sync_token.as_ref() == Some(&token) {
            self.stats.cache_hits += 1;
            return Ok(());
        }
        let (lineage, seq) = super::changes::head(conn)?;
        let options = CorpusLoadOptions {
            max_rows,
            include_historical,
        };

        if same_scope
            && self.applied_seq > 0
            && seq >= self.applied_seq
            && lineage == self.lineage
            && self.last_sync_token.as_ref().is_some_and(|last| {
                last.schema_version == token.schema_version
                    && last.max_rows == max_rows
                    && last.include_historical == include_historical
            })
        {
            if seq == self.applied_seq {
                self.stats.cache_hits += 1;
                self.last_sync_token = Some(token);
                return Ok(());
            }
            let mut ids = conn
                .prepare("SELECT id FROM bm25_changes WHERE seq>? AND seq<=?")?
                .query_map([self.applied_seq, seq], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            let since = self.applied_seq;
            self.applied_seq = 0;
            let selected = self
                .ranks
                .update(conn, scope, &options, Some(since), &mut ids)?;
            let records =
                super::scoring::load_records_by_id(conn, scope, &options, Some(&selected))?;
            let mut precomputed = load_bm25_node_stats(conn, &ids);
            for id in &ids {
                self.remove_doc_by_id(id);
            }
            for rec in records {
                let (doc, terms, hit) = build_sidecar_doc(
                    &rec.node,
                    precomputed.remove(&rec.node.id),
                    Some((rec.lifecycle_status, rec.importance_score, rec.visibility)),
                );
                if hit {
                    self.stats.sidecar_table_hits += 1
                } else {
                    self.stats.tokenized_nodes += 1
                }
                self.insert_doc(doc, terms);
            }
            self.stats.incremental_updates += ids.len() as u64;
            self.recompute_avgs();
            self.applied_seq = seq;
            self.last_sync_token = Some(token);
            return Ok(());
        }
        self.applied_seq = 0;
        self.ranks = Default::default();
        if seq > 0 {
            self.ranks
                .update(conn, scope, &options, None, &mut Vec::new())?;
        }
        let records = load_scoped_corpus_records(conn, scope, &options)?;
        let mut stale_or_missing_ids: Vec<String> = Vec::new();
        for rec in &records {
            let row = &rec.node;
            let hash = node_content_hash(row);
            let updated_at = row.updated_at.as_deref().unwrap_or_default();
            let unchanged = self
                .id_to_idx
                .get(&row.id)
                .and_then(|&idx| self.docs.get(idx))
                .and_then(|opt| opt.as_ref())
                .is_some_and(|doc| {
                    doc.updated_at == updated_at
                        && doc.content_hash == hash
                        && doc.lifecycle_status == rec.lifecycle_status
                        && doc.importance_score == rec.importance_score
                        && doc.visibility == rec.visibility
                });
            if !unchanged {
                stale_or_missing_ids.push(row.id.clone());
            }
        }

        let was_empty = self.active_docs == 0 && self.last_sync_token.is_none();
        if was_empty && !records.is_empty() {
            self.stats.cache_misses += 1;
        }

        let mut precomputed = if stale_or_missing_ids.is_empty() {
            HashMap::new()
        } else {
            load_bm25_node_stats(conn, &stale_or_missing_ids)
        };
        let had_updates = !stale_or_missing_ids.is_empty() || records.len() != self.active_docs;
        if had_updates {
            self.sync_records(&records, |id| precomputed.remove(id));
        } else {
            self.stats.cache_hits += 1;
        }
        self.lineage = lineage;
        self.applied_seq = seq;
        self.scope = Some(scope.clone());
        self.last_sync_token = Some(token);
        Ok(())
    }

    pub fn sync_from_conn(
        &mut self,
        conn: &Connection,
        scope: &Scope,
        max_rows: i64,
    ) -> Result<(), CoreError> {
        self.sync_from_conn_with_options(conn, scope, max_rows, false)
    }
}

#[path = "sidecar_subword.rs"]
mod sidecar_subword;

#[derive(Debug, Clone, Default)]
pub(crate) struct TermPostings {
    pub(super) rows: Vec<TermRow>,
    pub(super) export: std::sync::OnceLock<Vec<PostingEntry>>,
}

#[derive(Debug, Clone)]
pub(super) struct TermRow {
    pub doc_idx: usize,
    pub tf_title: usize,
    pub tf_tags: usize,
    pub tf_body: usize,
    pub tf_meta: usize,
}
