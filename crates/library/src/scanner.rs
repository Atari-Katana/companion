//! Heartbeat metadata scanner and 2-tick stability gate for `~/library`.
//!
//! 1. Responsibility: Walks `~/library` reading only OS metadata, hashing only after size/mtime stabilize.
//! 2. Why it exists: Prevents wasted SHA-256 hashing of unstable downloads and strictly honors `Declined` files.
//! 3. Architectural boundaries: Internal filesystem scanner coordinated by `LibraryService`.
//! 4. Dependencies: `sha2`, `hex`, `chrono`, `dreadnought-{core,storage}`.
//! 5. Relationships: Called on 10s heartbeat cadence by `LibraryScanSubscriber`.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Utc};
use dreadnought_core::{
    DomainEvent, EventBus, LibraryFileId, LibraryFileRecord, LibraryFileStatus,
};
use dreadnought_storage::LibraryRepository;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex as AsyncMutex;

use crate::error::LibraryError;

const SUPPORTED_EXTS: &[&str] = &["txt", "md", "pdf"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StabilitySample {
    size_bytes: u64,
    mtime_ns: i64,
    stable_ticks: u8,
}

struct DiscoveredFile {
    rel_path: String,
    abs_path: PathBuf,
    size_bytes: u64,
    mtime_ns: i64,
    ext: String,
}

struct ReadyToHash {
    file: DiscoveredFile,
    existing: Option<LibraryFileRecord>,
}

/// Lightweight metadata walker with 2-scan stability gating before SHA-256 hashing.
pub(crate) struct LibraryScanner {
    root_dir: PathBuf,
    repo: LibraryRepository,
    event_bus: EventBus,
    op_lock: Arc<AsyncMutex<()>>,
    stability: Mutex<HashMap<String, StabilitySample>>,
}

impl LibraryScanner {
    pub fn new(
        root_dir: PathBuf,
        repo: LibraryRepository,
        event_bus: EventBus,
        op_lock: Arc<AsyncMutex<()>>,
    ) -> Self {
        Self {
            root_dir,
            repo,
            event_bus,
            op_lock,
            stability: Mutex::new(HashMap::new()),
        }
    }

    pub async fn scan_once(&self) -> Result<Vec<LibraryFileRecord>, LibraryError> {
        let _guard = self.op_lock.lock().await;
        let now = Utc::now();
        let discovered = tokio::task::spawn_blocking({
            let root = self.root_dir.clone();
            move || collect_metadata(&root)
        })
        .await
        .map_err(|e| LibraryError::Validation(format!("scan task join failure: {e}")))??;

        let mut ready_to_hash: Vec<ReadyToHash> = Vec::new();

        for file in discovered {
            let existing = self.repo.get_by_rel_path(&file.rel_path).await?;
            if let Some(ref rec) = existing {
                if rec.status == LibraryFileStatus::Declined {
                    continue;
                }
                if rec.status == LibraryFileStatus::Deferred
                    && rec.deferred_until.is_some_and(|until| until > now)
                {
                    continue;
                }
                if rec.status == LibraryFileStatus::Ingested
                    && rec.size_bytes == file.size_bytes
                    && rec.mtime_ns == file.mtime_ns
                {
                    continue;
                }
            }

            let is_stable = {
                let mut map = self.stability.lock().expect("scanner stability lock");
                match map.get_mut(&file.rel_path) {
                    Some(sample)
                        if sample.size_bytes == file.size_bytes
                            && sample.mtime_ns == file.mtime_ns =>
                    {
                        sample.stable_ticks = sample.stable_ticks.saturating_add(1);
                        sample.stable_ticks >= 2
                    }
                    _ => {
                        map.insert(
                            file.rel_path.clone(),
                            StabilitySample {
                                size_bytes: file.size_bytes,
                                mtime_ns: file.mtime_ns,
                                stable_ticks: 1,
                            },
                        );
                        false
                    }
                }
            };

            if is_stable {
                ready_to_hash.push(ReadyToHash { file, existing });
            }
        }

        let mut promptable_new = Vec::new();
        for ReadyToHash {
            file:
                DiscoveredFile {
                    rel_path,
                    abs_path,
                    size_bytes,
                    mtime_ns,
                    ext,
                },
            existing,
        } in ready_to_hash
        {
            let hash = tokio::task::spawn_blocking(move || compute_sha256(&abs_path))
                .await
                .map_err(|e| LibraryError::Validation(format!("hash task failure: {e}")))??;

            let latest = match existing {
                Some(r) => Some(r),
                None => self.repo.get_by_rel_path(&rel_path).await?,
            };
            if let Some(mut rec) = latest {
                if rec.status == LibraryFileStatus::Declined {
                    continue;
                }
                if rec.content_hash.as_deref() == Some(&hash) {
                    // Metadata changed (e.g. touch) or already tracked with identical hash: refresh timestamps only.
                    if rec.status == LibraryFileStatus::Ingested {
                        rec.size_bytes = size_bytes;
                        rec.mtime_ns = mtime_ns;
                        rec.updated_at = now;
                        self.repo.upsert_file(&rec).await?;
                    } else if rec.status == LibraryFileStatus::New {
                        promptable_new.push(rec);
                    } else if rec.status == LibraryFileStatus::Deferred
                        && rec.deferred_until.is_none_or(|until| until <= now)
                    {
                        rec.status = LibraryFileStatus::New;
                        rec.deferred_until = None;
                        rec.updated_at = now;
                        self.repo.upsert_file(&rec).await?;
                        promptable_new.push(rec);
                    }
                    continue;
                }
                rec.size_bytes = size_bytes;
                rec.mtime_ns = mtime_ns;
                rec.content_hash = Some(hash);
                rec.status = LibraryFileStatus::New;
                rec.last_error = None;
                rec.updated_at = now;
                self.repo.upsert_file(&rec).await?;
                promptable_new.push(rec);
            } else {
                let rec = LibraryFileRecord {
                    id: LibraryFileId::new(),
                    rel_path,
                    size_bytes,
                    mtime_ns,
                    content_hash: Some(hash),
                    extension: ext,
                    status: LibraryFileStatus::New,
                    deferred_until: None,
                    declined_at: None,
                    chunk_count: 0,
                    last_error: None,
                    updated_at: now,
                };
                self.repo.upsert_file(&rec).await?;
                promptable_new.push(rec);
            }
        }

        if !promptable_new.is_empty() {
            let preview = promptable_new
                .iter()
                .take(5)
                .map(|f| f.rel_path.clone())
                .collect();
            self.event_bus.publish(DomainEvent::LibraryFilesDetected {
                count: promptable_new.len(),
                paths_preview: preview,
            });
        }

        Ok(promptable_new)
    }
}

/// Computes lowercase SHA-256 hex digest using buffered streaming I/O.
pub(crate) fn compute_sha256(path: &Path) -> Result<String, LibraryError> {
    let mut file = fs::File::open(path).map_err(|source| LibraryError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 32 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|source| LibraryError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn collect_metadata(root: &Path) -> Result<Vec<DiscoveredFile>, LibraryError> {
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    walk_dir(root, root, &mut out)?;
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(out)
}

fn walk_dir(root: &Path, dir: &Path, out: &mut Vec<DiscoveredFile>) -> Result<(), LibraryError> {
    let entries = fs::read_dir(dir).map_err(|source| LibraryError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry_res in entries {
        let entry = entry_res.map_err(|source| LibraryError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let meta = entry.metadata().map_err(|source| LibraryError::Io {
            path: path.clone(),
            source,
        })?;
        if meta.is_dir() {
            walk_dir(root, &path, out)?;
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let Some(ext) = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
        else {
            continue;
        };
        if !SUPPORTED_EXTS.contains(&ext.as_str()) {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_nanos()).ok())
            .unwrap_or(0);
        out.push(DiscoveredFile {
            rel_path: rel,
            abs_path: path,
            size_bytes: meta.len(),
            mtime_ns,
            ext,
        });
    }
    Ok(())
}

/// Formats UTC deferral cutoff (`now + hours`) consistently.
#[must_use]
pub(crate) fn defer_until(hours: i64) -> DateTime<Utc> {
    Utc::now() + chrono::Duration::hours(hours.max(1))
}
