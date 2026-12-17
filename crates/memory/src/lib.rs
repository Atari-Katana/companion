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
pub mod embedder;
pub mod error;
pub mod http_embedder;
pub mod llm_adapter;
pub mod service;
pub mod vector_store;

pub use bge_embedder::BgeSmallEmbedder;
pub use embedder::{DeterministicLexicalEmbedder, HybridEmbedder};
pub use error::MemoryServiceError;
pub use http_embedder::HttpEmbeddingProvider;
pub use llm_adapter::DreadnoughtLlmAdapter;
pub use service::{EngramMemoryService, library_scope, persona_scope, scope_key};
pub use vector_store::ScopedSqliteVectorStore;
