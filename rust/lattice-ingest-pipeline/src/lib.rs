pub mod chunk;
pub mod chunk_pieces;
pub mod doc_ir;
pub mod document_structure;
mod document_structure_parsers;
pub mod filters;
pub mod fingerprint;
pub mod hashes;
pub mod incremental_sync;
pub mod incremental_watch;
pub mod korean_structure;
pub mod math;
pub mod pages;
pub mod parse;
pub mod parts;
#[cfg(test)]
mod quality;
pub mod sections;
pub mod sheet_audit;
pub mod strategy;
pub mod watch;

pub use chunk::{
    chunk_meta_fields, typed_chunks, Chunk, ChunkMeta, DEFAULT_CHUNK_OVERLAP, DEFAULT_CHUNK_SIZE,
};
pub use chunk_pieces::{chunk_set_for, chunk_set_with, embedding_inputs, ChunkSet};
pub use doc_ir::{DocIR, Table};
pub use document_structure::{
    extract_document_structure, persist_structure_and_multimodal_overlay, DocumentStructurePlan,
    OcrVisionObservation, OcrVisionProvider,
};
pub use hashes::{
    chunk_id, content_id, file_content_hash, identity_hash, text_content_hash, vector_text_hash,
};
pub use incremental_sync::{
    reconcile_deleted_uris, sync_document_incremental, IncrementalSyncReceipt,
    IncrementalSyncRequest,
};
pub use incremental_watch::{
    DebouncedWatchConfig, DebouncedWatchEngine, DetectedMove, RawFsChange, WatchBatch,
};
pub use pages::{page_for_offset, pdf_page_offsets};
pub use parse::docx_document::{DocxBlock, DocxDocument, DocxPatch, DocxProposal};
pub use parse::hwpx_document::{BlockPatch, HwpxDocument, HwpxProposal};
pub use sections::{build_overlay, section_id, OverlayScope, SectionOverlay};
pub use strategy::chunk_strategy_for;
pub use watch::{ScanDiff, WatchConfig, WatchScanner, MAX_FILES_PER_SCAN};
