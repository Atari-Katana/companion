# Design Spec: `crates/library` — Personal Knowledge Library

## 1. Responsibilities & Boundaries
- Manages the user's local personal knowledge directory `~/library` (resolved via `dirs::home_dir()`, created automatically on startup if missing).
- Runs lightweight heartbeat metadata scanning, stability-gated SHA-256 hashing, interactive GUI new-file prompting with permanent decline memory, text extraction (`.txt`, `.md`, `.pdf`), chunking, and Engram storage with source provenance.

## 2. Heartbeat Metadata Scanner & Stability Gate (`scanner.rs`)

- Triggered by the `library_metadata_scan` heartbeat subscriber (default every 10s, timeout 5s, off the UI thread).
- Walks `~/library` reading only filesystem metadata (`path`, `size_bytes`, `mtime_ns`, `extension`). **Never hashes files on every tick.**
- **Stability Gate:**
  - When a file is newly discovered or its `(size_bytes, mtime_ns)` changes, record `observed_at` in an in-memory stability map and mark `PendingStability`.
  - Only after `(size_bytes, mtime_ns)` remains unchanged across **two consecutive scan cycles** (>= 10s quiet window, preventing hashing half-written downloads/copies) does it compute `SHA-256` and compare against `library_files.content_hash`.
- **State Machine per File:**
  - `New` -> surfaced to GUI (`DomainEvent::LibraryFilesDetected`) + Attention Beacon (`LibraryNewFiles`).
  - `Deferred { until }` -> hidden until deferred window elapses or manually ingested.
  - `Declined { declined_at }` -> **permanently persisted in SQLite (`library_files.declined_at`)**. Never re-prompted and never auto-ingested on future scans or restarts unless the user explicitly clicks "Ingest" in the Library UI or invokes a user-directed request.
  - `Ingested { content_hash, chunk_count, last_ingested_at }` -> skipped unless `content_hash` changes.
  - `Failed { error }` -> surfaces exact extraction/ingestion error in UI.

## 3. User Actions in GUI
For every `New` (or `Deferred`) file, the Library panel and notification action card present 3 explicit actions:
1. **Ingest Now:** Runs the ingestion pipeline under `ProgressService` (shows GPUI Progress Window if > 500ms).
2. **Defer:** Marks `Deferred` (snoozes prompt for configurable interval, e.g. 24h, while remaining available for manual/tool ingestion).
3. **Decline:** Persists `status = 'declined'` + `declined_at` in SQLite; clears related `LibraryNewFiles` beacon.

## 4. Ingestion Pipeline (`ingest.rs`)

`Validation -> Text Extraction -> Chunking -> Metadata Extraction -> Content Hashing -> Engram Storage -> Provenance Recording`

1. **Validation:** Verify file exists, readable, within size limit, supported extension (`.txt`, `.md`, `.pdf` minimum).
2. **Text Extraction:**
   - `.txt` / `.md`: UTF-8 read (with lossy fallback warning if non-UTF-8).
   - `.pdf`: Pure-Rust extraction via `lopdf =0.44.0` (`Document::load` + `extract_text` across pages, bounded error handling for encrypted/corrupt PDFs without panicking).
3. **Chunking:** Sentence/paragraph-aware sliding chunks (target ~1200 chars, ~150-char overlap) preserving markdown headings/page numbers.
4. **Metadata & Content Hashing:** Attach `LibraryProvenance { file_id, path, sha256, chunk_index, page_or_section }`.
5. **Engram Storage:** Insert chunks as `MemoryTier::Knowledge` facts (`source = "library:{rel_path}#chunk:{i}"`) into the designated scope (shared library scope or active persona scope, clearly tagged so facts carry full provenance).
6. **Provenance Recording:** Update `library_files` transactionally inside SQLite.

## 5. Rig Agent Tools (`crates/agents` integration)
- `library_list_files(status_filter)`
- `library_search(query, limit)`
- `library_ingest_deferred(file_id_or_path)` — **strictly rejects `Declined` files** (`ToolExecutionError::permission_denied("file was declined by user")`) unless an explicit override flag authorized by user action is set.
- `library_file_status(path)`
