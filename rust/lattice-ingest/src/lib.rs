#![allow(clippy::result_large_err)]

pub mod api;
pub mod browser_api;
pub mod local_files_api;
pub mod worker;

pub use api::{router, IngestApiConfig, CHUNK_PATH, PLAN_PATH};
pub use lattice_ingest_core::*;
pub use worker::{NoteIngestError, NoteIngestor, NoteReceipt, NoteSubmission, INGEST_INFLIGHT};
