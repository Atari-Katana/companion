//! Typed errors for `dreadnought-memory`.
//!
//! 1. Responsibility: Wraps `engram::MemoryError`, `StorageError`, and JSON/serialization failures.
//! 2. Why it exists: Preserves actionable diagnostics across embedded Engram operations.
//! 3. Architectural boundaries: Service error module.
//! 4. Dependencies: `thiserror`, `jamjet-engram`, `sqlx`.
//! 5. Relationships: Returned by `EngramMemoryService` methods.

use thiserror::Error;

/// Typed errors returned by `dreadnought-memory`.
#[derive(Debug, Error)]
pub enum MemoryServiceError {
    /// Error emitted by the underlying `jamjet-engram` library.
    #[error("engram error: {0}")]
    Engram(#[from] engram::MemoryError),

    /// Direct SQLite driver error during initialization or vector persistence.
    #[error("memory SQLite error: {0}")]
    Sqlx(#[from] sqlx::Error),
}
