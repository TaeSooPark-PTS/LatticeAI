#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    RustPlatform,
    SharedRead,
}

impl Owner {
    pub fn rust_may_write(self) -> bool {
        matches!(self, Owner::RustPlatform)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Owner::RustPlatform => "RUST_PLATFORM",
            Owner::SharedRead => "SHARED_READ",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableOwnership {
    pub file: &'static str,
    pub table: &'static str,
    pub owner: Owner,
    pub written_by: &'static str,
    pub note: &'static str,
}

pub const GRAPH_DB: &str = "knowledge_graph.sqlite";

pub const TABLES: &[TableOwnership] = &[
    TableOwnership {
        file: GRAPH_DB,
        table: "saved_collections",
        owner: Owner::RustPlatform,
        written_by: "lattice-retrieval/src/collections_api/mod.rs",
        note: "owner-scoped queries included in local SQLite snapshots",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "nodes",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "legacy node table; written by graph_write::GraphWriter since v11.6.0 §W3b",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "edges",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "FK to nodes with ON DELETE CASCADE; foreign_keys=ON makes that real on every write connection",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "chunks",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "chunking happens in lattice-ingest; the write is GraphWriter's",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "nodes_v2",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "kgv2 write-side; read path is LATTICEAI_KG_READ_V2-gated",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "edges_v2",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "edge_occurrences",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "one row per observation behind an edges_v2 row",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "vector_embeddings",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "the vector VALUES come from the native ONNX embedder (lattice_egress::text_models); the ROW is written by GraphWriter",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "vector_jobs",
        owner: Owner::RustPlatform,
        written_by: "lattice-ingest/src/jobs/queue.rs",
        note: "enqueued by GraphWriter; drained natively by lattice_ingest::jobs::index_api. Python no longer serves /api/index/drain",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "vector_index_operations",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "reindex audit trail",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "image_embeddings",
        owner: Owner::RustPlatform,
        written_by: "lattice-rag/src/onnx/vision.rs",
        note: "multimodal vectors; absent until an image is ingested",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "knowledge_sources",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "local_file_index",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "the folder-watch bookkeeping GraphWriter writes as it indexes",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "ingestion_provenance",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "ingestion_jobs",
        owner: Owner::RustPlatform,
        written_by: "lattice-ingest/src/local_files_api/jobs_store.rs",
        note: "job rows are written by the pipeline that runs the job; resume is still an HTTP call to the worker, never a Rust UPDATE",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "graph_meta",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "kg_meta",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "stamped by GraphWriter::bootstrap",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "storage_meta",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/dump.rs",
        note: "legacy engine marker; Rust only copies it during dump and restore, so it is absent on a Rust-built store",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "node_fts",
        owner: Owner::SharedRead,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "fts5(tokenize='trigram'); its node_fts_{data,idx,content,docsize,config} shadow tables are SQLite's, not ours",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "node_terms",
        owner: Owner::SharedRead,
        written_by: "lattice-graph-store/src/node_terms.rs",
        note: "contentless fts5 over the analyzed words of each node, keyed by node_term_docs.doc",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "node_term_docs",
        owner: Owner::SharedRead,
        written_by: "lattice-graph-store/src/node_terms.rs",
        note: "maps node_terms rows to nodes and says which analyzer rules indexed them",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "kgv2_nodes",
        owner: Owner::SharedRead,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "VIEW over nodes_v2; lattice_graph_store::read picks it when LATTICEAI_KG_READ_V2 allows",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "kgv2_edges",
        owner: Owner::SharedRead,
        written_by: "lattice-graph-store/src/graph_write/schema.rs",
        note: "VIEW over edges_v2",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "workspace_revisions",
        owner: Owner::RustPlatform,
        written_by: "lattice-base/src/store/workspace.rs",
        note: "state metadata",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "workspace_fields",
        owner: Owner::RustPlatform,
        written_by: "lattice-base/src/store/workspace.rs",
        note: "top-level types and scalar values",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "workspace_entries",
        owner: Owner::RustPlatform,
        written_by: "lattice-base/src/store/workspace.rs",
        note: "individual object members and ordered array items",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "workspace_os_legacy",
        owner: Owner::RustPlatform,
        written_by: "lattice-base/src/store/workspace.rs",
        note: "retained pre-migration snapshot",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "workspace_os_state",
        owner: Owner::RustPlatform,
        written_by: "lattice-platform/src/workspace/store.rs",
        note: "writable compatibility view over normalized workspace state",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "workspace_os_meta",
        owner: Owner::RustPlatform,
        written_by: "lattice-platform/src/workspace/store.rs",
        note: "",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "conversation_messages",
        owner: Owner::RustPlatform,
        written_by: "lattice-chat/src/turn.rs",
        note: "R4/R5 own direct history state (list, search, clear); since W3a the chat-turn record is native too (lattice_chat::turn), so there is no exception left",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "bm25_node_stats",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/bm25_stats.rs",
        note: "pre-tokenized BM25F field stats sidecar for O(1) retrieval",
    },
    TableOwnership {
        file: GRAPH_DB,
        table: "chunk_parents",
        owner: Owner::RustPlatform,
        written_by: "lattice-graph-store/src/graph_write/chunk_parents.rs",
        note: "v14.2.0 parent-child chunking; created on the first parent write, absent on legacy stores, read tolerantly",
    },
];

pub fn owner_of(table: &str) -> Option<Owner> {
    TABLES
        .iter()
        .find(|row| row.table == table)
        .map(|row| row.owner)
}

pub fn rust_may_write(table: &str) -> bool {
    owner_of(table).is_some_and(Owner::rust_may_write)
}

pub fn rust_owned() -> impl Iterator<Item = &'static TableOwnership> {
    TABLES.iter().filter(|row| row.owner.rust_may_write())
}

pub mod state_files {
    use super::Owner;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct StateStore {
        pub name: &'static str,
        pub owner: Owner,
        pub written_by: &'static str,
    }

    pub const USERS: &str = "users.json";
    pub const SESSIONS: &str = "sessions.json";
    pub const INVITATIONS: &str = "invitations.json";
    pub const AUDIT_LOG: &str = "audit_log.json";
    pub const VPC_CONFIG: &str = "vpc_config.json";
    pub const SSO_CONFIG: &str = "sso_config.json";
    pub const HOOKS: &str = "hooks.json";
    pub const HOOKS_RUNS: &str = "hooks_runs.json";
    pub const PERMISSION_QUEUE: &str = "permission_queue.json";
    pub const PERMISSION_MODE: &str = "permission_mode.json";
    pub const APPEARANCE: &str = "appearance.json";
    pub const AGENT_REGISTRY: &str = "agent_registry.json";
    pub const CUSTOM_MCPS: &str = "custom_mcps.json";
    pub const FUNNEL_METRICS: &str = "funnel_metrics.json";
    pub const WORKSPACE_OS: &str = "workspace_os.json";
    pub const CHAT_HISTORY: &str = "chat_history.json";
    pub const PROJECT_SESSIONS: &str = "project_sessions";
    pub const WORKSPACE_SNAPSHOTS: &str = "workspace_snapshots";
    pub const WORKSPACE_EXPORTS: &str = "workspace_exports";
    pub const KNOWLEDGE_GRAPH_BLOBS: &str = "knowledge_graph_blobs";
    /// Derived data only: never backed up, exported or restored.
    pub const ANSWER_CACHE: &str = "cag.sqlite";
    pub const DEVICE_IDENTITY: &str = "device_identity.key";
    /// Never backed up or restored: a second copy of these would count edits twice.
    pub const DEVICE_LEDGER: &str = "device_sync.sqlite";
    pub const DEVICE_SYNC_KEY: &str = "device_sync.key";
    pub const DEVICE_SETTINGS: &str = "device_sync.json";
    /// What was noticed on this device within a day: never backed up, exported or restored.
    pub const PERCEPTION: &str = "perception.sqlite";
    /// What this device may notice. A restore must not turn that on, so no backup takes it.
    pub const OBSERVATION_SETTINGS: &str = "observation.json";
    /// Repeatable steps on the desktop, by person. They hold names of controls and no values.
    pub const SCREEN_MACROS: &str = "screen_macros.json";

    /// Held while the application runs. It has no content and is never backed up.
    pub const AGENT_CHANGES_LOCK: &str = "agent_changes.lock";

    /// Copies of project code while a test is tried. They are removed after each use and never
    /// backed up.
    pub const CODE_BENCH: &str = "code_bench";

    /// The keys, encrypted. Backups keep a copy beside their pieces; no export takes it.
    pub const VAULT: &str = "vault";
    /// Encrypted backups of the other files here. A backup does not take the earlier ones.
    pub const CAPSULES: &str = "capsules";
    /// A backup that the next start puts in place.
    pub const CAPSULE_RESTORE: &str = "capsule_restore";

    /// Which workspaces were erased, and what is left to do. A restore must not undo that, so no
    /// backup takes it.
    pub const ERASURES: &str = "erasures.json";

    pub const STATE_FILES: &[StateStore] = &[
        StateStore {
            name: USERS,
            owner: Owner::RustPlatform,
            written_by: "lattice-auth/src/users.rs",
        },
        StateStore {
            name: SESSIONS,
            owner: Owner::RustPlatform,
            written_by: "lattice-auth/src/sessions.rs",
        },
        StateStore {
            name: INVITATIONS,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/workspaceos/invitations.rs",
        },
        StateStore {
            name: AUDIT_LOG,
            owner: Owner::RustPlatform,
            written_by: "lattice-auth/src/audit.rs",
        },
        StateStore {
            name: VPC_CONFIG,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/adminops/admin/config.rs",
        },
        StateStore {
            name: SSO_CONFIG,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/adminops/admin/config.rs",
        },
        StateStore {
            name: HOOKS,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform-agent/src/governance/hooks/store.rs",
        },
        StateStore {
            name: HOOKS_RUNS,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform-agent/src/governance/hooks/store.rs",
        },
        StateStore {
            name: PERMISSION_QUEUE,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/workspaceos/permissions.rs",
        },
        StateStore {
            name: PERMISSION_MODE,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/workspaceos/permission_mode.rs",
        },
        StateStore {
            name: APPEARANCE,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/workspaceos/permission_mode.rs",
        },
        StateStore {
            name: AGENT_REGISTRY,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform-agent/src/toolsurface/agent_registry.rs",
        },
        StateStore {
            name: CUSTOM_MCPS,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform-agent/src/toolsurface/mcp.rs",
        },
        StateStore {
            name: FUNNEL_METRICS,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/adminops/funnel_metrics.rs",
        },
        StateStore {
            name: WORKSPACE_OS,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/workspace/store.rs",
        },
        StateStore {
            name: CHAT_HISTORY,
            owner: Owner::SharedRead,
            written_by: "lattice-platform/src/adminops/admin/config.rs",
        },
        StateStore {
            name: PROJECT_SESSIONS,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/workspaceos/project_sessions.rs",
        },
        StateStore {
            name: WORKSPACE_SNAPSHOTS,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/workspaceos/workspace/snapshots.rs",
        },
        StateStore {
            name: WORKSPACE_EXPORTS,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/workspaceos/workspace/snapshots.rs",
        },
        StateStore {
            name: KNOWLEDGE_GRAPH_BLOBS,
            owner: Owner::RustPlatform,
            written_by: "lattice-graph-store/src/graph_write/mod.rs",
        },
        StateStore {
            name: ANSWER_CACHE,
            owner: Owner::RustPlatform,
            written_by: "lattice-graph-store/src/cag.rs",
        },
        StateStore {
            name: DEVICE_IDENTITY,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform/src/device_identity.rs",
        },
        StateStore {
            name: DEVICE_LEDGER,
            owner: Owner::RustPlatform,
            written_by: "lattice-sync/src/ledger.rs",
        },
        StateStore {
            name: DEVICE_SYNC_KEY,
            owner: Owner::RustPlatform,
            written_by: "lattice-host/src/gateway/devices/settings.rs",
        },
        StateStore {
            name: DEVICE_SETTINGS,
            owner: Owner::RustPlatform,
            written_by: "lattice-host/src/gateway/devices/settings.rs",
        },
        StateStore {
            name: AGENT_CHANGES_LOCK,
            owner: Owner::RustPlatform,
            written_by: "lattice-platform-agent/src/governance/agent_changes/mod.rs",
        },
        StateStore {
            name: PERCEPTION,
            owner: Owner::RustPlatform,
            written_by: "lattice-base/src/store/perception.rs",
        },
        StateStore {
            name: OBSERVATION_SETTINGS,
            owner: Owner::RustPlatform,
            written_by: "lattice-host/src/gateway/observation/settings.rs",
        },
        StateStore {
            name: SCREEN_MACROS,
            owner: Owner::RustPlatform,
            written_by: "lattice-host/src/gateway/screen/macros.rs",
        },
        StateStore {
            name: CODE_BENCH,
            owner: Owner::RustPlatform,
            written_by: "lattice-agent/src/tools/bench/mod.rs",
        },
        StateStore {
            name: VAULT,
            owner: Owner::RustPlatform,
            written_by: "lattice-vault/src/vault.rs",
        },
        StateStore {
            name: CAPSULES,
            owner: Owner::RustPlatform,
            written_by: "lattice-sync/src/capsule/mod.rs",
        },
        StateStore {
            name: CAPSULE_RESTORE,
            owner: Owner::RustPlatform,
            written_by: "lattice-sync/src/capsule/restore.rs",
        },
        StateStore {
            name: ERASURES,
            owner: Owner::RustPlatform,
            written_by: "lattice-host/src/gateway/vault/erase/journal.rs",
        },
    ];

    pub fn owner_of(name: &str) -> Option<Owner> {
        STATE_FILES
            .iter()
            .find(|row| row.name == name)
            .map(|row| row.owner)
    }
}
