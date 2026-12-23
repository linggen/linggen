//! # memory — memory types and storage
//!
//! Memory-store primitives. Each column of a row: `doc/memory-spec.md` § Fields.
//!
//! This module is deliberately thin: a [`Memory`] struct, its validated enums
//! ([`MemoryType`], [`Origin`], …), and the Arrow/LanceDB plumbing
//! that stores and retrieves them. CLI parsing, embedding, and extraction
//! pipelines live in sibling modules.

pub mod backups;
pub mod bars;
pub mod changes;
pub mod expiry;
pub mod hybrid;
pub mod index;
pub mod maintenance;
pub mod recall;
#[cfg(test)]
mod recall_cases_tests;
pub mod schema;
pub mod schema_version;
pub mod scope;
pub mod store;
pub mod types;
pub mod uses;

pub use bars::Bar;
pub use hybrid::{Ask, Candidate, Hit};
pub use recall::Recall;
pub use schema::{
    build_schema, memories_to_record_batch, record_batch_to_memories, SEMANTIC_TABLE_NAME,
    VECTOR_DIM,
};
pub use scope::RecallScope;
pub use store::{
    AccountScope, Filters, InsertOutcome, MemoryPatch, MemoryStore, ScopeWeigher, SortOrder,
    DEDUP_SIMILARITY_THRESHOLD,
};
pub use types::{LastWriter, Memory, MemoryType, Origin, ParseEnumError, Status, Tier};
