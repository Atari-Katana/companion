#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Embedded `jamjet-engram` memory orchestration with strict per-persona isolation.
//!
//! 1. Responsibility: Provides persona-scoped memory storage, hybrid recall, extraction, and consolidation.
//! 2. Why it exists: Wraps `jamjet-engram` with persistent scoped vectors and CPU-only embeddings.
//! 3. Architectural boundaries: Service layer; depends on `core`, `storage`, `engine`, `jamjet-engram`.
//! 4. Dependencies: `jamjet-engram`, `sqlx`, `async-trait`, `serde_json`, `thiserror`, `tracing`.
//! 5. Relationships: Consumed by `crates/persona`, `crates/app`, and future `context`/`verify`/`library`/`agents`.

pub mod bge_embedder;
mod bge_math;
mod bge_pool;
pub mod bge_tokenizer;
pub mod consolidation;
mod consolidation_synth;
pub mod embedder;
pub mod epistemic;
pub mod error;
pub mod extraction;
pub mod http_embedder;
pub mod llm_adapter;
pub mod retrieval;
pub mod service;
mod service_mgi;
pub mod temporal;
pub mod temporal_queries;
pub mod temporal_store;
pub mod vector_store;
mod vector_store_ops;

pub use bge_embedder::BgeSmallEmbedder;
pub use embedder::{DeterministicLexicalEmbedder, HybridEmbedder};
pub use epistemic::{ClauseGroundingResult, ExtractionTurnContext, GroundedFact};
pub use error::MemoryServiceError;
pub use http_embedder::HttpEmbeddingProvider;
pub use llm_adapter::DreadnoughtLlmAdapter;
pub use retrieval::{RecallBundle, RetrievedEvidence, query_asks_for_history};
pub use service::{EngramMemoryService, library_scope, persona_scope, scope_key};
pub use temporal::TemporalRelation;
pub use vector_store::ScopedSqliteVectorStore;
