//! Typed error definitions for SQLite storage operations.
//!
//! 1. Responsibility: Defines `StorageError` covering connection, integrity, migration, and query failures.
//! 2. Why it exists: Preserves actionable SQLite diagnostics without string erasure.
//! 3. Architectural boundaries: Infrastructure error module.
//! 4. Dependencies: `thiserror`, `sqlx`, `std::io`.
//! 5. Relationships: Returned by `Database` and all repository methods in `crates/storage`.

use std::path::PathBuf;

use thiserror::Error;

/// Errors returned by SQLite connection, migration, and repository operations.
#[derive(Debug, Error)]
pub enum StorageError {
    /// Failed to create parent directories or access the database path.
    #[error("filesystem error at {path}: {source}")]
    Io {
        /// Filesystem path.
        path: PathBuf,
        /// Underlying OS I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Underlying SQLx / SQLite error.
    #[error("SQLite error: {0}")]
    Sqlx(#[from] sqlx::Error),

    /// Startup `PRAGMA integrity_check` reported database corruption.
    #[error("SQLite integrity check failed: {0}")]
    IntegrityCheckFailed(String),

    /// Migration script execution failed.
    #[error("migration {version} ({name}) failed: {message}")]
    MigrationFailed {
        /// Migration version number.
        version: i64,
        /// Migration name.
        name: &'static str,
        /// Error details.
        message: String,
    },

    /// Stored row contained invalid enum, UUID, or timestamp encoding.
    #[error("corrupt stored field '{field}': {details}")]
    CorruptData {
        /// Column or field name.
        field: &'static str,
        /// Parse error details.
        details: String,
    },

    /// Requested domain constraint or safeguard rejected the operation.
    #[error("invalid storage operation: {0}")]
    InvalidOperation(String),
}
