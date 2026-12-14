//! Validation, `.txt`/`.md`/`.pdf` extraction, chunking, hashing, and Engram indexing.
//!
//! 1. Responsibility: Ingests approved/deferred `~/library` documents into Engram with file provenance.
//! 2. Why it exists: Keeps document extraction and chunking pure and testable independently of UI.
//! 3. Architectural boundaries: Service ingestion pipeline; honors declined-file locks.
//! 4. Dependencies: `lopdf`, `dreadnought-{core,memory,progress,storage}`, `jamjet-engram`.
//! 5. Relationships: Invoked by `LibraryService::ingest_file` and `crates/agents` library tools.

use std::fs;
use std::path::Path;

use chrono::Utc;
use dreadnought_core::{LibraryFileId, LibraryFileStatus, PersonaId};
use dreadnought_memory::EngramMemoryService;
use dreadnought_progress::{OperationKind, ProgressService};
use dreadnought_storage::LibraryRepository;
use engram::MemoryTier;
use lopdf::Document;

use crate::error::LibraryError;
use crate::scanner::compute_sha256;

const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PDF_DECOMPRESSED_BYTES: usize = 16 * 1024 * 1024;

/// Runs Validation -> Extraction -> Chunking -> Hashing -> Engram Storage -> Provenance Update.
pub(crate) async fn run_ingestion(
    root_dir: &Path,
    file_id: LibraryFileId,
    persona_id: PersonaId,
    allow_declined_override: bool,
    repo: &LibraryRepository,
    memory: &EngramMemoryService,
    progress: &ProgressService,
) -> Result<u32, LibraryError> {
    let rec = repo
        .get_by_id(file_id)
        .await?
        .ok_or_else(|| LibraryError::NotFound(file_id.to_string()))?;

    if rec.status == LibraryFileStatus::Declined && !allow_declined_override {
        return Err(LibraryError::DeclinedBlocked(rec.rel_path));
    }

    let op = progress.start(
        format!("Ingesting {}", rec.rel_path),
        OperationKind::LibraryIngestion,
        false,
    );

    let abs_path = root_dir.join(&rec.rel_path);
    let outcome = perform_ingest(
        &abs_path,
        &rec.rel_path,
        &rec.extension,
        persona_id,
        memory,
        &op,
    )
    .await;

    match outcome {
        Ok((hash, chunk_count)) => {
            repo.mark_ingested(file_id, &hash, chunk_count, Utc::now())
                .await?;
            op.complete();
            Ok(chunk_count)
        }
        Err(err) => {
            let msg = err.to_string();
            let _ = repo.mark_failed(file_id, &msg, Utc::now()).await;
            op.fail(msg);
            Err(err)
        }
    }
}

async fn perform_ingest(
    abs_path: &Path,
    rel_path: &str,
    ext: &str,
    persona_id: PersonaId,
    memory: &EngramMemoryService,
    op: &dreadnought_progress::OperationHandle,
) -> Result<(String, u32), LibraryError> {
    let meta = fs::metadata(abs_path).map_err(|source| LibraryError::Io {
        path: abs_path.to_path_buf(),
        source,
    })?;
    if !meta.is_file() {
        return Err(LibraryError::NotFound(rel_path.to_owned()));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(LibraryError::Validation(format!(
            "{rel_path} exceeds 64 MiB ingestion cap ({} bytes)",
            meta.len()
        )));
    }

    let path_c = abs_path.to_path_buf();
    let ext_owned = ext.to_ascii_lowercase();
    let rel_owned = rel_path.to_owned();
    let (hash, raw_text) =
        tokio::task::spawn_blocking(move || -> Result<(String, String), LibraryError> {
            let hash = compute_sha256(&path_c)?;
            let text = extract_text_from_file(&path_c, &ext_owned, &rel_owned)?;
            Ok((hash, text))
        })
        .await
        .map_err(|e| LibraryError::Validation(format!("extraction task panic: {e}")))??;

    let chunks = chunk_document_text(&raw_text, 1200, 150);
    if chunks.is_empty() {
        return Err(LibraryError::Validation(format!(
            "no extractable text found in {rel_path}"
        )));
    }

    let total = chunks.len() as u64;
    let cancel_token = op.cancellation_token();
    for (idx, chunk) in chunks.iter().enumerate() {
        if cancel_token.is_cancelled() {
            return Err(LibraryError::Validation(
                "library ingestion cancelled by user".to_owned(),
            ));
        }
        let provenance = format!("library:{rel_path}#chunk:{idx}");
        memory
            .store_fact(
                persona_id,
                chunk,
                MemoryTier::Knowledge,
                Some("library"),
                Some(&provenance),
            )
            .await?;
        op.set_progress((idx as u64) + 1, total);
    }

    let count = u32::try_from(chunks.len()).unwrap_or(u32::MAX);
    Ok((hash, count))
}

fn extract_text_from_file(path: &Path, ext: &str, rel_path: &str) -> Result<String, LibraryError> {
    match ext {
        "txt" | "md" => {
            let bytes = fs::read(path).map_err(|source| LibraryError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            match String::from_utf8(bytes) {
                Ok(s) => Ok(s),
                Err(e) => {
                    tracing::warn!(%rel_path, "Non-UTF-8 bytes encountered; applying lossy decoding");
                    Ok(String::from_utf8_lossy(e.as_bytes()).into_owned())
                }
            }
        }
        "pdf" => {
            let doc = Document::load(path).map_err(|e| LibraryError::PdfExtraction {
                path: path.to_path_buf(),
                details: e.to_string(),
            })?;
            let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
            if pages.is_empty() {
                return Err(LibraryError::PdfExtraction {
                    path: path.to_path_buf(),
                    details: "PDF contains zero pages".to_owned(),
                });
            }
            let mut combined = String::new();
            for page in pages {
                let text = doc
                    .extract_text_with_limit(&[page], MAX_PDF_DECOMPRESSED_BYTES)
                    .map_err(|e| LibraryError::PdfExtraction {
                        path: path.to_path_buf(),
                        details: format!("page {page}: {e}"),
                    })?;
                if !text.trim().is_empty() {
                    combined.push_str(&format!("[Page {page}]\n{}\n\n", text.trim()));
                }
            }
            Ok(combined)
        }
        other => Err(LibraryError::UnsupportedType(other.to_owned())),
    }
}

/// Splits document prose into bounded overlapping chunks respecting paragraph/line boundaries.
#[must_use]
pub fn chunk_document_text(text: &str, target_chars: usize, overlap_chars: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let target = target_chars.max(200);
    let overlap = overlap_chars.min(target / 2);

    let mut chunks = Vec::new();
    let chars: Vec<char> = trimmed.chars().collect();
    let mut start = 0usize;

    while start < chars.len() {
        let hard_end = (start + target).min(chars.len());
        let mut end = hard_end;
        if hard_end < chars.len() {
            // Prefer breaking on newline or whitespace near the target ceiling.
            for idx in ((start + target / 2)..hard_end).rev() {
                if chars[idx] == '\n' || chars[idx].is_whitespace() {
                    end = idx + 1;
                    break;
                }
            }
        }
        let piece: String = chars[start..end].iter().collect();
        let cleaned = piece.trim().to_owned();
        if !cleaned.is_empty() {
            chunks.push(cleaned);
        }
        if end >= chars.len() {
            break;
        }
        let next_start = end.saturating_sub(overlap);
        start = if next_start <= start { end } else { next_start };
    }
    chunks
}
