//! Rig tools for Personal Knowledge Library listing, searching, status checks, and deferred ingestion.
//!
//! 1. Responsibility: Exposes library inspection/search/ingest tools strictly honoring declined-file locks.
//! 2. Why it exists: Lets agents surface and ingest deferred `~/library` documents without overriding declines.
//! 3. Architectural boundaries: Service tool adapter over `LibraryService`.
//! 4. Dependencies: `rig-core`, `schemars`, `serde`, `companion-{core,library}`.
//! 5. Relationships: Registered by `crates/agents/src/runner.rs`.

use companion_core::{LibraryFileStatus, PersonaId};
use companion_library::{LibraryError, LibraryService};
use rig_core::tool::{Tool, ToolContext, ToolExecutionError, args_schema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn map_library_error(err: LibraryError) -> ToolExecutionError {
    match err {
        LibraryError::NotFound(_) => ToolExecutionError::not_found(err.to_string()),
        LibraryError::UnsupportedType(_) | LibraryError::Validation(_) => {
            ToolExecutionError::invalid_args(err.to_string())
        }
        LibraryError::DeclinedBlocked(_) => ToolExecutionError::refused(err.to_string()),
        LibraryError::Io { .. }
        | LibraryError::Storage(_)
        | LibraryError::Memory(_)
        | LibraryError::PdfExtraction { .. } => ToolExecutionError::other(err.to_string()),
    }
}

/// Arguments for `library_list`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct LibraryListArgs {
    /// Optional status filter: `new`, `deferred`, `declined`, `ingested`, or `failed`.
    #[serde(default)]
    pub status: Option<String>,
}

/// Summary of one tracked file in `~/library`.
#[derive(Debug, Serialize)]
pub struct LibraryFileSummary {
    /// Relative path inside `~/library`.
    pub rel_path: String,
    /// Current lifecycle status.
    pub status: String,
    /// Size in bytes.
    pub size_bytes: u64,
    /// Count of ingested chunks.
    pub chunk_count: u32,
}

/// Rig tool listing tracked files under `~/library`.
#[derive(Clone)]
pub struct LibraryListTool {
    library: LibraryService,
}

impl LibraryListTool {
    /// Creates a new library listing tool.
    #[must_use]
    pub const fn new(library: LibraryService) -> Self {
        Self { library }
    }
}

impl Tool for LibraryListTool {
    const NAME: &'static str = "library_list";
    type Args = LibraryListArgs;
    type Output = Vec<LibraryFileSummary>;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "List files tracked in the user's personal knowledge library (`~/library`) optionally filtered by status."
            .to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let filter = match args.status.as_deref() {
            None => None,
            Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "new" => Some(LibraryFileStatus::New),
                "deferred" => Some(LibraryFileStatus::Deferred),
                "declined" => Some(LibraryFileStatus::Declined),
                "ingested" => Some(LibraryFileStatus::Ingested),
                "failed" => Some(LibraryFileStatus::Failed),
                _ => {
                    return Err(ToolExecutionError::invalid_args(format!(
                        "invalid status filter `{raw}`"
                    )));
                }
            },
        };
        let files = self
            .library
            .list_files(filter)
            .await
            .map_err(map_library_error)?;

        Ok(files
            .into_iter()
            .map(|f| LibraryFileSummary {
                rel_path: f.rel_path,
                status: f.status.as_str().to_owned(),
                size_bytes: f.size_bytes,
                chunk_count: f.chunk_count,
            })
            .collect())
    }
}

/// Arguments for `library_search`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct LibrarySearchArgs {
    /// Search query across ingested library chunks for the active persona.
    pub query: String,
    /// Maximum number of provenance hits (clamped between 1 and 15).
    #[serde(default = "default_search_limit")]
    pub limit: usize,
}

const fn default_search_limit() -> usize {
    5
}

/// Search hit returned by `library_search`.
#[derive(Debug, Serialize)]
pub struct LibrarySearchOutputItem {
    /// Matched chunk excerpt.
    pub text: String,
    /// Provenance tag (`library:<rel_path>#chunk:<idx>`).
    pub provenance: String,
}

/// Rig tool searching ingested library chunks inside the active persona's scope.
#[derive(Clone)]
pub struct LibrarySearchTool {
    persona_id: PersonaId,
    library: LibraryService,
}

impl LibrarySearchTool {
    /// Creates a new persona-scoped library search tool.
    #[must_use]
    pub const fn new(persona_id: PersonaId, library: LibraryService) -> Self {
        Self {
            persona_id,
            library,
        }
    }
}

impl Tool for LibrarySearchTool {
    const NAME: &'static str = "library_search";
    type Args = LibrarySearchArgs;
    type Output = Vec<LibrarySearchOutputItem>;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Search ingested documents from `~/library` with chunk provenance for the active persona."
            .to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let q = args.query.trim();
        if q.is_empty() {
            return Err(ToolExecutionError::invalid_args("query must not be empty"));
        }
        let hits = self
            .library
            .search_library(self.persona_id, q, args.limit.clamp(1, 15))
            .await
            .map_err(map_library_error)?;
        Ok(hits
            .into_iter()
            .map(|h| LibrarySearchOutputItem {
                text: h.text,
                provenance: h.provenance,
            })
            .collect())
    }
}

/// Arguments for `library_status`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct LibraryStatusArgs {
    /// Relative path inside `~/library` (e.g. `notes/design.md`).
    pub rel_path: String,
}

/// Detailed status response for one file.
#[derive(Debug, Serialize)]
pub struct LibraryStatusOutput {
    /// Whether the file exists in the index.
    pub found: bool,
    /// Current status if tracked.
    pub status: Option<String>,
    /// Chunk count ingested.
    pub chunk_count: u32,
    /// Last ingestion error if failed.
    pub last_error: Option<String>,
}

/// Rig tool inspecting tracking status of a single `~/library` file.
#[derive(Clone)]
pub struct LibraryStatusTool {
    library: LibraryService,
}

impl LibraryStatusTool {
    /// Creates a new library file status inspector tool.
    #[must_use]
    pub const fn new(library: LibraryService) -> Self {
        Self { library }
    }
}

impl Tool for LibraryStatusTool {
    const NAME: &'static str = "library_status";
    type Args = LibraryStatusArgs;
    type Output = LibraryStatusOutput;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Inspect the tracking, deferral, decline, or ingestion status of a specific file in `~/library`."
            .to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let rel = args.rel_path.trim();
        if rel.is_empty() {
            return Err(ToolExecutionError::invalid_args(
                "rel_path must not be empty",
            ));
        }
        let rec = self
            .library
            .file_status(rel)
            .await
            .map_err(map_library_error)?;
        Ok(match rec {
            Some(r) => LibraryStatusOutput {
                found: true,
                status: Some(r.status.as_str().to_owned()),
                chunk_count: r.chunk_count,
                last_error: r.last_error,
            },
            None => LibraryStatusOutput {
                found: false,
                status: None,
                chunk_count: 0,
                last_error: None,
            },
        })
    }
}

/// Arguments for `library_ingest_deferred`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct LibraryIngestArgs {
    /// Relative path of a non-declined library file (e.g., `deferred` or `new`) to ingest.
    pub rel_path: String,
}

/// Result returned when ingesting a library file.
#[derive(Debug, Serialize)]
pub struct LibraryIngestOutput {
    /// Relative path ingested.
    pub rel_path: String,
    /// Number of chunks written into Engram.
    pub chunks_ingested: u32,
}

/// Rig tool ingesting deferred or newly stabilized files while strictly refusing declined files.
#[derive(Clone)]
pub struct LibraryIngestDeferredTool {
    persona_id: PersonaId,
    library: LibraryService,
}

impl LibraryIngestDeferredTool {
    /// Creates a new deferred-file ingestion tool bound to `persona_id`.
    #[must_use]
    pub const fn new(persona_id: PersonaId, library: LibraryService) -> Self {
        Self {
            persona_id,
            library,
        }
    }
}

impl Tool for LibraryIngestDeferredTool {
    const NAME: &'static str = "library_ingest_deferred";
    type Args = LibraryIngestArgs;
    type Output = LibraryIngestOutput;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Ingest a deferred or pending `~/library` file into the active persona's Engram memory. Permanently declined files are strictly refused."
            .to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let rel = args.rel_path.trim();
        if rel.is_empty() {
            return Err(ToolExecutionError::invalid_args(
                "rel_path must not be empty",
            ));
        }
        let rec = self
            .library
            .file_status(rel)
            .await
            .map_err(map_library_error)?
            .ok_or_else(|| {
                ToolExecutionError::not_found(format!("library file `{rel}` not tracked"))
            })?;

        if rec.status == LibraryFileStatus::Declined {
            return Err(ToolExecutionError::refused(format!(
                "file `{rel}` is permanently declined and cannot be ingested by an agent"
            )));
        }

        // Strict non-negotiable invariant: agents NEVER pass allow_declined_override = true.
        match self
            .library
            .ingest_file(rec.id, self.persona_id, false)
            .await
        {
            Ok(chunks_ingested) => Ok(LibraryIngestOutput {
                rel_path: rel.to_owned(),
                chunks_ingested,
            }),
            Err(LibraryError::DeclinedBlocked(_)) => Err(ToolExecutionError::refused(format!(
                "file `{rel}` is permanently declined"
            ))),
            Err(err) => Err(map_library_error(err)),
        }
    }
}
