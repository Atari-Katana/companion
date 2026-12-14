//! Personal knowledge library domain records and lifecycle status models.
//!
//! 1. Responsibility: Defines `LibraryFileStatus` and `LibraryFileRecord`.
//! 2. Why it exists: Gives `storage`, `library`, `ui`, and `agents` a strongly typed contract.
//! 3. Architectural boundaries: Pure domain value types; no filesystem or database driver imports.
//! 4. Dependencies: `chrono`, `serde`, `crate::ids::LibraryFileId`.
//! 5. Relationships: Persisted by `LibraryRepository` and orchestrated by `crates/library`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::LibraryFileId;

/// Ingestion lifecycle status of a file discovered in `~/library`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryFileStatus {
    /// Newly stabilized file awaiting user decision (`Ingest Now` / `Defer` / `Decline`).
    New,
    /// User deferred prompting until `deferred_until` (still eligible for explicit ingestion).
    Deferred,
    /// Permanently declined by the user; never re-prompted or auto-ingested unless overridden.
    Declined,
    /// Successfully chunked and stored into Engram with provenance.
    Ingested,
    /// Last ingestion attempt failed with `last_error`.
    Failed,
}

impl LibraryFileStatus {
    /// Stable SQLite representation.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Deferred => "deferred",
            Self::Declined => "declined",
            Self::Ingested => "ingested",
            Self::Failed => "failed",
        }
    }

    /// Parses a SQLite status string.
    #[must_use]
    pub fn from_db_str(s: &str) -> Self {
        match s {
            "deferred" => Self::Deferred,
            "declined" => Self::Declined,
            "ingested" => Self::Ingested,
            "failed" => Self::Failed,
            _ => Self::New,
        }
    }
}

/// Persisted metadata and ingestion status for a file under `~/library`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryFileRecord {
    /// Unique record identifier.
    pub id: LibraryFileId,
    /// Path relative to `library_dir` using forward slashes.
    pub rel_path: String,
    /// Last observed file size in bytes.
    pub size_bytes: u64,
    /// Last observed modification timestamp in Unix nanoseconds.
    pub mtime_ns: i64,
    /// Lowercase SHA-256 hex digest computed after metadata stabilizes.
    pub content_hash: Option<String>,
    /// Lowercase file extension without leading dot (e.g., `"md"`, `"txt"`, `"pdf"`).
    pub extension: String,
    /// Current lifecycle state.
    pub status: LibraryFileStatus,
    /// Optional timestamp until which user prompts remain deferred.
    pub deferred_until: Option<DateTime<Utc>>,
    /// Permanent decline timestamp; blocks auto-ingestion and re-prompting.
    pub declined_at: Option<DateTime<Utc>>,
    /// Number of indexed Engram chunks from the latest successful ingestion.
    pub chunk_count: u32,
    /// Exact error description when `status == Failed`.
    pub last_error: Option<String>,
    /// Last database update timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}
