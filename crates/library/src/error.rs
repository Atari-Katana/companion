//! Typed error definitions for the Personal Knowledge Library subsystem.
//!
//! 1. Responsibility: Defines `LibraryError` covering I/O, PDF extraction, declined-file guards, and persistence.
//! 2. Why it exists: Surfaces exact extraction and permission failures to UI and agent tools.
//! 3. Architectural boundaries: Library service error type.
//! 4. Dependencies: `thiserror`, `dreadnought-{storage,memory}`.
//! 5. Relationships: Returned by `LibraryService`, `LibraryScanner`, and `LibraryIngestor`.

use std::path::PathBuf;

use thiserror::Error;

/// Errors produced by library scanning, validation, extraction, or ingestion.
#[derive(Debug, Error)]
pub enum LibraryError {
    /// Filesystem I/O failure accessing `~/library` or a target document.
    #[error("library I/O error at {path}: {source}")]
    Io {
        /// Affected path.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// SQLite persistence failure.
    #[error("library storage error: {0}")]
    Storage(#[from] dreadnought_storage::StorageError),

    /// Engram indexing failure.
    #[error("library memory indexing error: {0}")]
    Memory(#[from] dreadnought_memory::MemoryServiceError),

    /// Referenced file record does not exist in SQLite or on disk.
    #[error("library file not found: {0}")]
    NotFound(String),

    /// File extension is outside the supported `.txt`, `.md`, `.pdf` set.
    #[error("unsupported library file extension: {0}")]
    UnsupportedType(String),

    /// File exceeds safety size cap or produced zero extractable text.
    #[error("library validation error: {0}")]
    Validation(String),

    /// PDF parsing or text decoding failed.
    #[error("PDF extraction failed for {path}: {details}")]
    PdfExtraction {
        /// Failing PDF path.
        path: PathBuf,
        /// Exact `lopdf` failure details.
        details: String,
    },

    /// Attempted to auto-ingest or agent-ingest a file explicitly declined by the user.
    #[error("file '{0}' was permanently declined by the user and requires explicit approval")]
    DeclinedBlocked(String),
}
