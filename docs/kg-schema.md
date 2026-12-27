[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./kg-schema.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/kg-schema.md)

# Knowledge Graph Schema

Current release: **16.1.1 — Trusted Local Workspace**.

Spec reference: `lattice_ai_full_spec.pptx` slides 20, 21, and 22  
Implementation: `rust/lattice-graph-store/src/graph_write/` (`schema.rs`, `spatial_schema.rs`, `spatial.rs`, `taxonomy.rs`)

> **16.0.0 Spatial Studio Ledgers**: 16.0.0 kept `KG_DB_FORMAT_VERSION` at `4`. Two additive, trigger-free local tables (`spatial_bookmarks` with soft-delete and `spatial_export_jobs` with unique idempotency keys) store 3D camera bookmarks and `.glb`/`.blend` export state, paired with deterministic `graph_revision(conn)` hashing and `.latticebrain` archive ledger counts.
>
> **16.1.0, format 5**: adds the commit log with its lineage id, per-scope clocks and outbox, the Korean term index, and the scope withdrawal log. `lattice-graph-store` owns the schema. Before the upgrade the host stores a verified copy in `backups/pre-upgrade/` and keeps the newest three. 16.0.0 cannot open an upgraded store; restore the copy to go back.

---

## One-Line Summary

> **Nodes are every *noun* in the workspace. Edges are every *verb*.**  
> Every node can carry an embedding vector, and every edge carries
> `(direction, type, weight, confidence, evidence)`.

---

## Node

```
Node {
  id          string          // durable and unique, a kind and a hash ("document:9f2c…")
  type        NodeType        // one of the 10 core types below (plus additive extensions)
  label       string          // human-readable short name (<=240 chars)
  attrs       object          // structured type-specific metadata
  embedding   float[1024]?    // semantic vector (optional, recommended)
  owner_id    string?         // owning user
  visibility  Visibility      // private | internal | shared | public
  created_at  ISO8601 UTC (offset-free YYYY-MM-DDTHH:MM:SS, unified across Rust & Python)
  updated_at  ISO8601 UTC (offset-free YYYY-MM-DDTHH:MM:SS, unified across Rust & Python)
}
```

### Core Node Type Catalog

| Type | Meaning | Representative `attrs` |
|------|---------|------------------------|
| `CONVERSATION` | Full conversation session | `started_at`, `model_id`, `mode` |
| `MESSAGE` | Single utterance | `role`, `tokens`, `parent_id` |
| `FILE` | Uploaded or linked file | `mime`, `sizeBytes`, `pageCount`, `lang` |
| `CHUNK` | Split segment of a file | `parent_file`, `offset`, `length` |
| `CODE_SYMBOL` | Function, class, or module | `path`, `lang`, `signature` |
| `CONCEPT` | Extracted concept or tag | `aliases[]`, `extractor` |
| `PERSON` | User or collaborator | `email`, `role` |
| `MODEL` | Local or remote LLM | `provider`, `runtime`, `quantization` |
| `TOOL` | MCP server or external tool | `scope`, `version`, `capabilities[]` |
| `PROJECT` | Topic-scoped workspace | `description`, `members[]` |

---

## Edge

```
Edge {
  id           string          // durable and unique
  source       string          // source node id
  target       string          // target node id (directed)
  type         EdgeType        // one of the canonical edge types below
  weight       float [0..1]    // relationship strength
  confidence   float [0..1]    // extraction/inference confidence
  evidence     string[]        // supporting message/chunk IDs
  created_by   string          // extractor:llm-gemma-4-12b | rule:regex | user
  created_at   ISO8601 UTC
}
```

### Core Edge Type Catalog

| Type | Suggested `source → target` | Meaning |
|------|-----------------------------|---------|
| `CONTAINS` | `FILE → CHUNK` | File contains chunk |
| `MENTIONS` | `MESSAGE` / `FILE` / `CHUNK` → `CONCEPT` / `PERSON` / `MODEL` / `TOOL` | Mentions or references in text |
| `REFERENCES` | `FILE` / `MESSAGE` / `CHUNK` → same | Explicit reference or link |
| `REPLIES_TO` | `MESSAGE → MESSAGE` | Reply relationship |
| `AUTHORED_BY` | `FILE` / `MESSAGE` / `CONVERSATION` → `PERSON` | Author attribution |
| `USES` | `PROJECT` / `CONVERSATION` → `TOOL` / `MODEL` | Tool or model usage |
| `DERIVED_FROM` | `CHUNK` / `FILE` → same | Summary or transformation lineage |
| `SIMILAR_TO` | ANY ↔ ANY | Cosine-similarity link (self allowed) |
| `DEPENDS_ON` | `CODE_SYMBOL → CODE_SYMBOL` | Code dependency |
| `TAGGED_AS` | ANY → `CONCEPT` | Tagging |
| `VERSION_OF` | `FILE → FILE` | Version history |
| `GRANTS_ACCESS` | `PERSON → FILE` / `CONVERSATION` / `PROJECT` | Access grant |

**Endpoint rules are advice.** Nothing checks them when an edge is written. What is
enforced is the vocabulary: `edge_type_from_legacy` turns every edge type into one of
`EDGE_TYPES` in `taxonomy.rs`, and an unknown one becomes `MENTIONS`. The word that was
given stays in `legacy_type`.

---

## Current Knowledge-Graph-First Entities & Relations

8.4.0 promoted "all data sources converge into the Knowledge Graph" to a
first-class schema contract. The types below are **additive** — they do not
break existing mappings, and unknown types still fall back to `CONCEPT` /
`MENTIONS`. A new domain entity needs one entry in `NODE_TYPES` or `EDGE_TYPES` plus
aliases in `LEGACY_NODE_MAP` / `LEGACY_EDGE_MAP`. The tables here explain the most
important types. `taxonomy.rs` has all 49 node types and 39 edge types.

### Additional Node Types

| Type | Meaning | Representative `attrs` / Provenance |
|------|---------|-------------------------------------|
| `SOURCE` | Provenance node for an ingested source (file, URL, browser tab, git, etc.) | `source_type`, `source_uri`, `content_hash`, `captured_at` |
| `REPOSITORY` | Git repository | `remote`, `branch`, `head` |
| `MEETING` | Meeting or call | `started_at`, `attendees[]` |
| `ORGANIZATION` | Organization, company, or team | `domain`, `members[]` |
| `WORKFLOW` | Workflow definition or run | `workflow_id`, `status` |
| `AGENT` | Agent (role / execution actor) | `role`, `model_id` |
| `SECTION` | Document section (span covered by one heading) | `heading_path`, `depth`, `document` — actively emitted since v12.0.0 |

### Additional Edge Types

| Type | Suggested `source → target` | Meaning |
|------|-----------------------------|---------|
| `INDEXED_FROM` | ANY → `SOURCE` | Which source this node was indexed from (provenance) |
| `MODIFIED_BY` | ANY → `PERSON` | Last modifier |
| `BELONGS_TO_PROJECT` | ANY → `PROJECT` | Project membership |
| `PART_OF` | ANY → ANY | Component / containment hierarchy |
| `HAS_CHUNK` | `SECTION` → `CHUNK` | Text chunk belonging to a section |
| `CONTRADICTS` | ANY ↔ ANY | Two statements conflict with one another |
| `DISCUSSED_IN` | `CONCEPT` / `DECISION` → `MEETING` / `CHAT` | Where an item was discussed |
| `DECIDED_BY` | `DECISION` → `PERSON` | Decision maker |
| `GENERATED_BY` | ANY → `AGENT` / `MODEL` / `WORKFLOW` | Generating actor |
| `USED_BY_AGENT` | ANY → `AGENT` | Consumed by an agent |

### Section Tree (v12.0.0)

`Section` nodes and `PART_OF` / `HAS_CHUNK` edges existed in the taxonomy
earlier, but **nothing emitted them**. Since v12.0.0, the typed chunker's
`heading_path` (heading trail joined by `" > "`, e.g.
`Architecture > Storage`) no longer stays trapped in chunk metadata strings —
it materializes as a tree in the graph:

```
Document ──◄PART_OF── Section(Architecture) ──◄PART_OF── Section(Architecture > Storage)
                                                               │
                                                           HAS_CHUNK
                                                               ▼
                                                             Chunk
```

| Element | Rule |
|---------|------|
| `Section` node | `label` is the section heading (final segment); full trail lives in `attrs`. The ID is a deterministic hash of `(document, heading_path)` so re-ingestion is idempotent. |
| `Section —PART_OF→ Section` / `Document` | Spine of the table of contents. Top-level sections attach directly to the document. |
| `Section —HAS_CHUNK→ Chunk` | Links each text chunk to the heading that governs it. |
| Headingless documents | **Create no sections.** Inventing an "Untitled Section" per file would put names into the graph that the author never wrote. |
| Write path | Written only after the document lands, exclusively via `GraphWriter::upsert_nodes` / `upsert_edges` — no schema widening. |

Both "which section did this fact come from?" and "what else lives in that
section?" are now answerable directly from the graph. Measured on the release
corpus: **549 of 555 triples** carry section provenance.

### Contradictions and Evidence Classification (v12.0.0)

`CONTRADICTS` previously existed only in the vocabulary. Since v12.0.0,
extraction **actually produces** `PART_OF` and `CONTRADICTS`, edges are written
with explicit direction and type, and `evidence` records whether a relationship
came from a verb phrase or co-occurrence. Contradictions are never resolved
silently — they surface as Review Center proposals, and `valid_from` /
`valid_to` are stamped only after human approval.

### Unified Ingestion Shape

Every source enters the graph in the same canonical shape:

```
SOURCE ──INDEXED_FROM◄── Document/File ──CONTAINS──► Chunk[]
   ▲                          │
   │                          └──(mentions/contains)──► Concept / Task / Decision …
provenance(source_type, source_uri, content_hash, captured_at, modified_at,
           owner, workspace_id, permissions, pipeline, embedded, linked)
```

- **Content nodes** (Document/File/web nodes) are idempotent on `content_hash` —
  re-ingesting identical content updates/links instead of creating duplicates.
- Every content node has an `INDEXED_FROM` edge to a `SOURCE` node so
  **provenance is always explainable**.
- Provenance is embedded in `metadata.provenance` and also recorded in the
  auditable `ingestion_provenance` table.
- Local folder ingestion projects the same `workspace_id` across Computer,
  Drive, Folder, File, Chunk, Concept, and semantic nodes and partitions new
  IDs per workspace. Existing unscoped local folders reproject into the
  personal Brain while preserving existing node IDs and never silently
  reassigning a folder to a different workspace.

Implementation: since v11.6.0 the single entry point is Rust's native ingest
door (`lattice-ingest` → `lattice_knowledge::graph_write`), which normalizes files,
local folders, URLs, browser tabs, and text into this shape.
The HTTP routes live in `lattice-ingest`. The route handlers use content hashes and extraction quality scores from `lattice-ingest-pipeline`. The Python `lattice_brain/` package was removed in 15.3.0.

---

## Example (Matches Spec Slide 22)

```json
{
  "node": {
    "id":         "node:01HX7K…",
    "type":       "FILE",
    "label":      "LatticeAI_ProductSpec.pdf",
    "embedding":  [0.014, -0.231, "…", 0.082],
    "attrs":      { "mime": "application/pdf",
                    "pageCount": 24, "lang": "ko" },
    "owner_id":   "user_seoljun",
    "visibility": "private",
    "created_at": "2026-05-20T05:30:00Z"
  },
  "edge": {
    "id":         "edge:01HX7M…",
    "source":     "node:01HX7K…",        // FILE
    "target":     "node:01HX5A…",        // CONCEPT  'MCP'
    "type":       "MENTIONS",
    "weight":     0.82,
    "confidence": 0.91,
    "evidence":   ["chunk:01HX7K…#p3", "chunk:01HX7K…#p11"],
    "created_by": "extractor:llm-gemma-4-12b"
  }
}
```

---

## Migration (Legacy → v2)

Legacy `nodes` / `edges` tables written by pre-v2 releases used free-form
string types (including Korean verb strings).
`rust/lattice-graph-store/src/graph_write/taxonomy.rs` carries `LEGACY_EDGE_MAP` and
`LEGACY_NODE_MAP` to normalize them into canonical types (see the
[Korean mirror](./ko/kg-schema.md) or `taxonomy.rs` for the exact legacy
Korean verb literals):

| Legacy Edge Family (Korean / Free-Form Verbs) | → v2 edge type |
|-----------------------------------------------|-----------------|
| Mentions / describes / relates-to verbs | `MENTIONS` |
| Contains verbs | `CONTAINS` |
| Resolves / connects / triggers verbs | `REFERENCES` |
| Depends-on verbs | `DEPENDS_ON` |
| Compares verbs | `SIMILAR_TO` |
| Uses / supports verbs | `USES` |
| Extends verbs | `DERIVED_FROM` |
| Creates verbs | `AUTHORED_BY` |
| Wrote / uploaded verbs | `WROTE` / `UPLOADED_BY` |
| Replaces / supersedes verbs | `VERSION_OF` |

| Legacy Node Type (Free-Form String) | → v2 node type |
|-------------------------------------|-----------------|
| `Code` | `CODE_SYMBOL` |
| `Concept`, `Tag` | `CONCEPT` |
| `Feature`, `Error` | `FEATURE`, `ERROR` |
| `Person`, `User` | `PERSON` |
| `File`, `Page`, `Sheet`, `Slide` | `FILE`, `PAGE`, `SHEET`, `SLIDE` |
| `Document`, `Report`, `Plan`, `Proposal` | `DOCUMENT` |
| `Message`, `AIResponse` | `MESSAGE`, `AI_RESPONSE` |
| `Model` | `MODEL` |
| `Tool`, `MCP` | `TOOL` |
| `Project`, `Workspace` | `PROJECT` |

### Execution

Migration runs **automatically on host startup** without a separate CLI: when
`GraphWriter::bootstrap` runs, `graph_write::schema::bootstrap` creates or heals
the v2 schema (additive columns healed in place via `ALTER`, `edges_v2` key
changes rebuilt via create → copy → swap, and a stale projection version
re-projected from the legacy tables) and backfills legacy data into v2. Existing `nodes` / `edges` tables are not
dropped. Since format 4, `nodes_v2` / `edges_v2` are the write master while
legacy tables are updated inside the same transaction as a compatibility
projection for older import/API consumers. Before a database of an older format is
changed, the host stores a verified copy in `backups/pre-upgrade/`. The current format is
5, recorded in `PRAGMA user_version` and in `db_format_version` of `kg_meta`. A database
of a newer format is not opened.

---

## Temporal State and Parent Chunks (v14.2.0)

- `chunk_parents(id, source_node, parent_index, text, metadata_json, created_at)`
  is an additive table, created on first parent write; `source_node` cascades on
  delete. Child chunks carry `parent_id` in chunk metadata.
- `SUPERSEDES` edges point from the new version to the old one. Retrieval reads
  `status` (`active` / `superseded`), `valid_from`, `valid_until`, and
  `superseded_by` from node metadata, lifecycle, and inbound edges.
- Watch-folder documents record `document_version` and purge the replaced
  revision's chunks. Note, browser-tab, and upload re-ingest keep older versions
  and mark them superseded.

### Reading a past day

`lattice_graph_store::as_of::snapshot` reads the graph for two times without writing. The valid time is the day a fact holds on. The transaction time is the day up to which the graph had learned it. A replacement or an end that was recorded later does not count yet, so an earlier answer stays the same. A fact without a stated start counts from the day it was saved, except for the entity types in `ENTITY_NODE_TYPES`, such as people, organizations and projects, which have no start. `Chunk` nodes are read as passages of their document. `POST /api/brain/as-of/ask` takes `question`, `valid_at` and `known_at`.

---

## Embeddings

- Dimension: set by the active embedder (the installed ONNX text model's
  dimension, 384 for the hash fallback); `LATTICEAI_VECTOR_DIM` overrides it
- Storage: SQLite `BLOB` column of little-endian `f32` values (`lattice-knowledge::embeddings`)
- Search: defaults to native HNSW with exact cosine rescoring
  (`hnsw+rescore`). Workspace and lifecycle filters constrain the rescoring
  queries. Search falls back to the exact scan when there are too few eligible
  candidates or the index is unavailable. Legacy `*.hnsw` files remain on disk.
- Embedder: runs natively in `lattice-host` through ONNX Runtime once a text
  model is installed with `POST /harness/models/setup` (stored under
  `<data dir>/models`, never downloaded at query time). Index ids are
  `onnx:<name>:<dim>`. An explicit `LATTICEAI_EMBEDDING_PROVIDER=hash|ollama|openai`
  still applies; hash vectors are labelled `grade='fallback'` and are never
  presented as semantic vectors. With no model installed, search is
  BM25/keyword only and reports `unavailable`. Vector identity is filtered by
  `(model, dim)`; vectors from another model are reported stale
  (`needs_reindex`) and never silently mixed.
- Keyword search: since v4, an FTS5 trigram index (`node_fts`) replaces `LIKE`
  scans while preserving Korean substring recall. On SQLite builds without
  FTS5/trigram, the `LIKE` path continues to work and is reported honestly via
  `index_status().storage.fts_enabled`.

---

## Usage (Rust)

All graph writes go through the single-writer `GraphWriter`
(`lattice_knowledge::graph_write`). Ingestion, conversations, curation, and imports
call its typed methods, such as `upsert_nodes` and `upsert_edges`, which turn every type
into one of the types in `taxonomy.rs`. Reads go through `lattice_knowledge::read` and the
retrieval crate. From a shell, the same paths are reachable through the host:

```bash
lattice-host ingest --port 14825 ./meeting-notes.md
lattice-host search --port 14825 --mode keyword Aurora
```

`graph_write::schema::schema_versions()` reports the projection and DB format
versions, and `GET /api/index/status` reports index and FTS readiness.

## Ledgers Outside the Fact Graph (15.4.0)

These additive, local-only tables live in the same SQLite file but are never
projected as graph nodes, so a scenario or a rule can never be retrieved as a
fact:

- `task_specs`, `task_spec_revisions`, `task_spec_events`: taught task specs,
  their immutable revisions, and activation history (`lattice-knowledge::task_spec`).
  Corrections that produced a rule are recorded in `knowledge_corrections`
  with target kind `task_spec`.
- `whatif_scenarios`: saved what-if calculations with their inputs and
  computed receipts (`lattice-knowledge::scenario_store`).
  Rows with `branch_json` are branches: changed values, formulas, a schedule
  and nodes assumed wrong, with `parent_id` naming the branch they came from
  (`lattice-knowledge::branch`). `lattice-graph-store::impact` follows what rests
  on such a node. Both compute on a read-only connection.
- `entity_merge_audit`, `entity_do_not_merge`: which relationships each merge
  moved (with the edge table and the earlier SAME_AS link), and the pairs a
  person marked as different. `entity_resolution_ext::Separations` reads both
  for every proposal, link and merge.
- `collection_runs`: per-owner collection run history with result-id hashes
  and watermarks (128 runs per owner).

`.latticebrain` archives record row counts for these ledgers in the manifest
`ledgers` map.

## Decision Ledger

- `decision_records`: one row per decision with its options, choice, reason,
  assumptions, expected result, review day and pinned evidence
  (`lattice-graph-store::decision_store`, rules in `lattice-knowledge::decision`).
- `decision_outcomes`: the reported results. The last one counts, and earlier
  ones stay.

SQLite triggers refuse to change or delete a row of either table, and each row
carries a hash that is checked when it is read. An archive restore accepts only
triggers whose text matches those of the app. Pinned evidence holds
the title and an excerpt, a hash of the whole text, the valid time, the time it
was recorded and the graph revision. The detail view compares that with today.

A decision is also a `Decision` node with `REFERENCES` edges to its evidence.
The node is flagged `local_only`, so shares, paired devices and cloud answers
leave it out, and it never holds the stated probability.
`GET /api/brain/calibration` computes how well those probabilities matched each
time it is asked and stores nothing. Only the owner adds a
result or replaces a decision. Members of the workspace read it when the owner
shares it, without the text of evidence that they may not see.

### v4 Columns (T3b/T3c)

- `nodes_v2.workspace_id` — `NULL` means legacy-global (data predating
  workspace scoping). Since 9.1.0, normal workspace reads exclude it unless
  a compatibility path asks for it with `include_legacy_global`.
- `nodes_v2.visibility` — scoped writes use `workspace`/`private`; unscoped
  writes use `legacy` (existing shared data is never silently rewritten to
  `private`).
- `nodes_v2.superseded_by` — revision chain (`mark_superseded`).
- `edge_occurrences` — every observed occurrence of a relation
  (`observed_at`, `weight`, `source`).

If workspace projection lookup fails or a node's scope cannot be verified, the
node is treated as private (returning an empty result or propagating the
error). Fail-open paths that treat projection failures as legacy-global and
expose data across workspaces are strictly forbidden.
