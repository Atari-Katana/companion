//! Transactional SQLite persistence repository for `~/library` indexed files.
//!
//! 1. Responsibility: Stores metadata, stability hashes, deferrals, permanent declines, and ingestion provenance.
//! 2. Why it exists: Guarantees declined files stay declined across restarts and avoids duplicate ingestion.
//! 3. Architectural boundaries: Infrastructure repository; only SQLite persistence logic.
//! 4. Dependencies: `sqlx`, `chrono`, `companion-core`, `crate::{error,pool}`.
//! 5. Relationships: Called by `crates/library` scanner/ingestor and `crates/app`.

use chrono::{DateTime, Utc};
use companion_core::{LibraryFileId, LibraryFileRecord, LibraryFileStatus};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::error::StorageError;
use crate::pool::Database;

/// SQLite repository managing `library_files`.
#[derive(Debug, Clone)]
pub struct LibraryRepository {
    db: Database,
}

impl LibraryRepository {
    /// Creates a repository backed by `db`.
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    /// Inserts or updates a file record transactionally by `rel_path`.
    pub async fn upsert_file(&self, rec: &LibraryFileRecord) -> Result<(), StorageError> {
        let _ = self.upsert_file_canonical(rec).await?;
        Ok(())
    }

    /// Inserts or updates a file record by `rel_path` and returns the canonical persisted [`LibraryFileId`].
    pub async fn upsert_file_canonical(
        &self,
        rec: &LibraryFileRecord,
    ) -> Result<LibraryFileId, StorageError> {
        let mut tx = self.db.pool().begin().await?;
        sqlx::query(
            "INSERT INTO library_files (
                id, rel_path, size_bytes, mtime_ns, content_hash, extension,
                status, deferred_until, declined_at, chunk_count, last_error, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(rel_path) DO UPDATE SET
                size_bytes = excluded.size_bytes,
                mtime_ns = excluded.mtime_ns,
                content_hash = excluded.content_hash,
                extension = excluded.extension,
                status = excluded.status,
                deferred_until = excluded.deferred_until,
                declined_at = excluded.declined_at,
                chunk_count = excluded.chunk_count,
                last_error = excluded.last_error,
                updated_at = excluded.updated_at
            WHERE library_files.status != 'declined'",
        )
        .bind(rec.id.to_string())
        .bind(&rec.rel_path)
        .bind(rec.size_bytes.cast_signed())
        .bind(rec.mtime_ns)
        .bind(&rec.content_hash)
        .bind(&rec.extension)
        .bind(rec.status.as_str())
        .bind(rec.deferred_until.map(|d| d.to_rfc3339()))
        .bind(rec.declined_at.map(|d| d.to_rfc3339()))
        .bind(i64::from(rec.chunk_count))
        .bind(&rec.last_error)
        .bind(rec.updated_at.to_rfc3339())
        .execute(&mut *tx)
        .await?;

        let id_str: String = sqlx::query_scalar("SELECT id FROM library_files WHERE rel_path = ?1")
            .bind(&rec.rel_path)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        id_str
            .parse::<LibraryFileId>()
            .map_err(|e| StorageError::CorruptData {
                field: "library_files.id",
                details: e.to_string(),
            })
    }

    /// Fetches a single file record by its relative path.
    pub async fn get_by_rel_path(
        &self,
        rel_path: &str,
    ) -> Result<Option<LibraryFileRecord>, StorageError> {
        let row = sqlx::query(
            "SELECT id, rel_path, size_bytes, mtime_ns, content_hash, extension,
                    status, deferred_until, declined_at, chunk_count, last_error, updated_at
             FROM library_files WHERE rel_path = ?1",
        )
        .bind(rel_path)
        .fetch_optional(self.db.pool())
        .await?;
        row.as_ref().map(decode_library_row).transpose()
    }

    /// Fetches a single file record by [`LibraryFileId`].
    pub async fn get_by_id(
        &self,
        id: LibraryFileId,
    ) -> Result<Option<LibraryFileRecord>, StorageError> {
        let row = sqlx::query(
            "SELECT id, rel_path, size_bytes, mtime_ns, content_hash, extension,
                    status, deferred_until, declined_at, chunk_count, last_error, updated_at
             FROM library_files WHERE id = ?1",
        )
        .bind(id.to_string())
        .fetch_optional(self.db.pool())
        .await?;
        row.as_ref().map(decode_library_row).transpose()
    }

    /// Lists all tracked library files ordered by `updated_at DESC`.
    pub async fn list_all(&self) -> Result<Vec<LibraryFileRecord>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, rel_path, size_bytes, mtime_ns, content_hash, extension,
                    status, deferred_until, declined_at, chunk_count, last_error, updated_at
             FROM library_files ORDER BY updated_at DESC",
        )
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_library_row).collect()
    }

    /// Lists tracked library files filtered by status.
    pub async fn list_by_status(
        &self,
        status: LibraryFileStatus,
    ) -> Result<Vec<LibraryFileRecord>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, rel_path, size_bytes, mtime_ns, content_hash, extension,
                    status, deferred_until, declined_at, chunk_count, last_error, updated_at
             FROM library_files WHERE status = ?1 ORDER BY updated_at DESC",
        )
        .bind(status.as_str())
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_library_row).collect()
    }

    /// Permanently marks a file as [`LibraryFileStatus::Declined`].
    pub async fn mark_declined(
        &self,
        id: LibraryFileId,
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        let ts = now.to_rfc3339();
        let res = sqlx::query(
            "UPDATE library_files
             SET status = 'declined', declined_at = ?2, deferred_until = NULL, last_error = NULL, updated_at = ?2
             WHERE id = ?1",
        )
        .bind(id.to_string())
        .bind(&ts)
        .execute(self.db.pool())
        .await?;
        if res.rows_affected() == 0 {
            return Err(StorageError::InvalidOperation(format!(
                "library file {id} not found"
            )));
        }
        Ok(())
    }

    /// Marks a file as [`LibraryFileStatus::Deferred`] until `until`, refusing declined files.
    pub async fn mark_deferred(
        &self,
        id: LibraryFileId,
        until: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        let res = sqlx::query(
            "UPDATE library_files
             SET status = 'deferred', deferred_until = ?2, last_error = NULL, updated_at = ?3
             WHERE id = ?1 AND status != 'declined'",
        )
        .bind(id.to_string())
        .bind(until.to_rfc3339())
        .bind(now.to_rfc3339())
        .execute(self.db.pool())
        .await?;
        if res.rows_affected() == 0 {
            return Err(StorageError::InvalidOperation(format!(
                "library file {id} not found or permanently declined"
            )));
        }
        Ok(())
    }

    /// Updates ingestion completion metadata and hash transactionally, refusing declined files.
    pub async fn mark_ingested(
        &self,
        id: LibraryFileId,
        content_hash: &str,
        chunk_count: u32,
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        self.mark_ingested_with_override(id, content_hash, chunk_count as usize, false, now)
            .await
    }

    /// Updates ingestion completion metadata and hash, optionally overriding `Declined` status.
    pub async fn mark_ingested_with_override(
        &self,
        id: LibraryFileId,
        content_hash: &str,
        chunk_count: usize,
        allow_declined_override: bool,
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        let sql = if allow_declined_override {
            "UPDATE library_files
             SET status = 'ingested', content_hash = ?2, chunk_count = ?3,
                 deferred_until = NULL, declined_at = NULL, last_error = NULL, updated_at = ?4
             WHERE id = ?1"
        } else {
            "UPDATE library_files
             SET status = 'ingested', content_hash = ?2, chunk_count = ?3,
                 deferred_until = NULL, declined_at = NULL, last_error = NULL, updated_at = ?4
             WHERE id = ?1 AND status != 'declined'"
        };
        let count_i64 = i64::try_from(chunk_count).unwrap_or(i64::MAX);
        let res = sqlx::query(sql)
            .bind(id.to_string())
            .bind(content_hash)
            .bind(count_i64)
            .bind(now.to_rfc3339())
            .execute(self.db.pool())
            .await?;
        if res.rows_affected() == 0 {
            return Err(StorageError::InvalidOperation(format!(
                "library file {id} not found or permanently declined"
            )));
        }
        Ok(())
    }

    /// Deletes a tracked library file row by `rel_path` when removed from disk.
    pub async fn delete_by_rel_path(&self, rel_path: &str) -> Result<bool, StorageError> {
        let res = sqlx::query("DELETE FROM library_files WHERE rel_path = ?1")
            .bind(rel_path)
            .execute(self.db.pool())
            .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Records an exact ingestion error string on `id`, refusing declined files.
    pub async fn mark_failed(
        &self,
        id: LibraryFileId,
        err: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        let res = sqlx::query(
            "UPDATE library_files
             SET status = 'failed', last_error = ?2, updated_at = ?3
             WHERE id = ?1 AND status != 'declined'",
        )
        .bind(id.to_string())
        .bind(err)
        .bind(now.to_rfc3339())
        .execute(self.db.pool())
        .await?;
        if res.rows_affected() == 0 {
            return Err(StorageError::InvalidOperation(format!(
                "library file {id} not found or permanently declined"
            )));
        }
        Ok(())
    }
}

fn decode_library_row(row: &SqliteRow) -> Result<LibraryFileRecord, StorageError> {
    let id_str: String = row.try_get("id")?;
    let id = id_str
        .parse::<LibraryFileId>()
        .map_err(|e| StorageError::CorruptData {
            field: "library_files.id",
            details: e.to_string(),
        })?;
    let size_raw: i64 = row.try_get("size_bytes")?;
    let chunk_raw: i64 = row.try_get("chunk_count")?;
    let status_str: String = row.try_get("status")?;
    let updated_raw: String = row.try_get("updated_at")?;
    let deferred_raw: Option<String> = row.try_get("deferred_until")?;
    let declined_raw: Option<String> = row.try_get("declined_at")?;

    Ok(LibraryFileRecord {
        id,
        rel_path: row.try_get("rel_path")?,
        size_bytes: size_raw.cast_unsigned(),
        mtime_ns: row.try_get("mtime_ns")?,
        content_hash: row.try_get("content_hash")?,
        extension: row.try_get("extension")?,
        status: LibraryFileStatus::from_db_str(&status_str),
        deferred_until: deferred_raw
            .as_deref()
            .map(|s| parse_dt("library_files.deferred_until", s))
            .transpose()?,
        declined_at: declined_raw
            .as_deref()
            .map(|s| parse_dt("library_files.declined_at", s))
            .transpose()?,
        chunk_count: u32::try_from(chunk_raw.max(0)).unwrap_or(u32::MAX),
        last_error: row.try_get("last_error")?,
        updated_at: parse_dt("library_files.updated_at", &updated_raw)?,
    })
}

fn parse_dt(field: &'static str, raw: &str) -> Result<DateTime<Utc>, StorageError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| StorageError::CorruptData {
            field,
            details: e.to_string(),
        })
}
