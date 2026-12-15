//! Facade service orchestrating `~/library` scanning, deferral, permanent decline, ingestion, and search.
//!
//! 1. Responsibility: Exposes async commands and search queries over indexed library files.
//! 2. Why it exists: Centralizes `LibraryScanner`, `LibraryIngestor`, and `LibraryRepository` ownership.
//! 3. Architectural boundaries: Service layer; injected into `crates/app` and `crates/agents`.
//! 4. Dependencies: `tokio`, `chrono`, `companion-{core,memory,progress,storage}`.
//! 5. Relationships: Triggered by heartbeat, UI actions, and Rig agent tools.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use companion_core::{EventBus, LibraryFileId, LibraryFileRecord, LibraryFileStatus, PersonaId};
use companion_memory::EngramMemoryService;
use companion_progress::ProgressService;
use companion_storage::{Database, LibraryRepository};
use tokio::sync::Mutex as AsyncMutex;

use crate::error::LibraryError;
use crate::ingest::run_ingestion;
use crate::scanner::{LibraryScanner, defer_until};

/// Provenance-tagged snippet returned when searching ingested library content.
#[derive(Debug, Clone, PartialEq)]
pub struct LibrarySearchHit {
    /// Fact text snippet.
    pub text: String,
    /// Provenance source (`library:{rel_path}#chunk:{i}`).
    pub provenance: String,
    /// Fact creation timestamp.
    pub created_at: chrono::DateTime<Utc>,
}

/// High-level Personal Knowledge Library orchestrator.
#[derive(Clone)]
pub struct LibraryService {
    root_dir: PathBuf,
    repo: LibraryRepository,
    memory: EngramMemoryService,
    progress: ProgressService,
    scanner: Arc<LibraryScanner>,
    op_lock: Arc<AsyncMutex<()>>,
}

impl LibraryService {
    /// Creates a new [`LibraryService`] rooted at `root_dir`.
    #[must_use]
    pub fn new(
        root_dir: PathBuf,
        db: &Database,
        memory: EngramMemoryService,
        progress: ProgressService,
        event_bus: EventBus,
    ) -> Self {
        let repo = LibraryRepository::new(db.clone());
        let op_lock = Arc::new(AsyncMutex::new(()));
        let scanner = Arc::new(LibraryScanner::new(
            root_dir.clone(),
            repo.clone(),
            event_bus,
            Arc::clone(&op_lock),
        ));
        Self {
            root_dir,
            repo,
            memory,
            progress,
            scanner,
            op_lock,
        }
    }

    /// Runs one metadata-and-stability scan pass returning newly promptable files.
    pub async fn scan_once(&self) -> Result<Vec<LibraryFileRecord>, LibraryError> {
        self.scanner.scan_once().await
    }

    /// Lists all tracked library files.
    pub async fn list_files(
        &self,
        status_filter: Option<LibraryFileStatus>,
    ) -> Result<Vec<LibraryFileRecord>, LibraryError> {
        match status_filter {
            Some(status) => Ok(self.repo.list_by_status(status).await?),
            None => Ok(self.repo.list_all().await?),
        }
    }

    /// Looks up a file record by ID or relative path.
    pub async fn file_status(
        &self,
        rel_path: &str,
    ) -> Result<Option<LibraryFileRecord>, LibraryError> {
        Ok(self.repo.get_by_rel_path(rel_path).await?)
    }

    /// Defers prompting for `file_id` for `hours` (default 24h in UI).
    pub async fn defer_file(&self, file_id: LibraryFileId, hours: i64) -> Result<(), LibraryError> {
        let _guard = self.op_lock.lock().await;
        let now = Utc::now();
        self.repo
            .mark_deferred(file_id, defer_until(hours), now)
            .await?;
        Ok(())
    }

    /// Permanently declines `file_id` in SQLite; never re-prompts or auto-ingests.
    pub async fn decline_file(&self, file_id: LibraryFileId) -> Result<(), LibraryError> {
        let _guard = self.op_lock.lock().await;
        self.repo.mark_declined(file_id, Utc::now()).await?;
        Ok(())
    }

    /// Ingests `file_id` into the shared library Engram scope.
    /// Rejects `Declined` files unless `allow_declined_override` is explicitly `true`.
    pub async fn ingest_file(
        &self,
        file_id: LibraryFileId,
        persona_id: PersonaId,
        allow_declined_override: bool,
    ) -> Result<u32, LibraryError> {
        let _guard = self.op_lock.lock().await;
        run_ingestion(
            &self.root_dir,
            file_id,
            persona_id,
            allow_declined_override,
            &self.repo,
            &self.memory,
            &self.progress,
        )
        .await
    }

    /// Searches ingested library chunks in the shared global library Engram scope.
    pub async fn search_library(
        &self,
        _persona_id: PersonaId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<LibrarySearchHit>, LibraryError> {
        let facts = self
            .memory
            .recall_library(query, limit.saturating_mul(2).max(6))
            .await?;
        let hits = facts
            .into_iter()
            .filter_map(|f| {
                let src = f.source?;
                if !src.starts_with("library:") {
                    return None;
                }
                Some(LibrarySearchHit {
                    text: f.text,
                    provenance: src,
                    created_at: f.created_at,
                })
            })
            .take(limit.max(1))
            .collect();
        Ok(hits)
    }
}
