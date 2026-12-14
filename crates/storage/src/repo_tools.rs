//! SQLite repository persisting visible agent tool executions tied to assistant messages.
//!
//! 1. Responsibility: Stores and lists `ToolExecutionRecord` rows in `tool_executions`.
//! 2. Why it exists: Preserves full tool provenance, sanitized args, errors, and timings across restarts.
//! 3. Architectural boundaries: Infrastructure repository; SQLite persistence only.
//! 4. Dependencies: `sqlx`, `chrono`, `dreadnought-core`, `crate::{error,pool}`.
//! 5. Relationships: Called by `crates/app` during agent runs and thread hydration.

use chrono::{DateTime, Utc};
use dreadnought_core::{
    ConversationId, MessageId, ToolExecutionId, ToolExecutionRecord, ToolExecutionStatus,
};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::error::StorageError;
use crate::pool::Database;

/// SQLite repository managing `tool_executions`.
#[derive(Debug, Clone)]
pub struct ToolRepository {
    db: Database,
}

impl ToolRepository {
    /// Creates a repository backed by `db`.
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    /// Inserts or updates a tool execution record transactionally.
    pub async fn upsert_execution(&self, rec: &ToolExecutionRecord) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT OR REPLACE INTO tool_executions (
                id, message_id, tool_name, args_json, result_json, error_text,
                duration_ms, status, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )
        .bind(rec.id.to_string())
        .bind(rec.message_id.to_string())
        .bind(&rec.tool_name)
        .bind(&rec.sanitized_args_json)
        .bind(&rec.result_summary)
        .bind(&rec.error_text)
        .bind(rec.duration_ms)
        .bind(rec.status.as_str())
        .bind(rec.created_at.to_rfc3339())
        .execute(self.db.pool())
        .await?;
        Ok(())
    }

    /// Lists all tool executions belonging to messages inside `conversation_id` in chronological order.
    pub async fn list_for_conversation(
        &self,
        conversation_id: ConversationId,
    ) -> Result<Vec<ToolExecutionRecord>, StorageError> {
        let rows = sqlx::query(
            "SELECT te.id, te.message_id, te.tool_name, te.args_json, te.result_json,
                    te.error_text, te.duration_ms, te.status, te.created_at
             FROM tool_executions te
             INNER JOIN messages m ON m.id = te.message_id
             WHERE m.conversation_id = ?1
             ORDER BY te.created_at ASC",
        )
        .bind(conversation_id.to_string())
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_tool_row).collect()
    }
}

fn decode_tool_row(row: &SqliteRow) -> Result<ToolExecutionRecord, StorageError> {
    let id = row
        .try_get::<String, _>("id")?
        .parse::<ToolExecutionId>()
        .map_err(|e| StorageError::CorruptData {
            field: "tool_executions.id",
            details: e.to_string(),
        })?;
    let message_id = row
        .try_get::<String, _>("message_id")?
        .parse::<MessageId>()
        .map_err(|e| StorageError::CorruptData {
            field: "tool_executions.message_id",
            details: e.to_string(),
        })?;
    let created_raw: String = row.try_get("created_at")?;
    let created_at = DateTime::parse_from_rfc3339(&created_raw)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| StorageError::CorruptData {
            field: "tool_executions.created_at",
            details: e.to_string(),
        })?;

    Ok(ToolExecutionRecord {
        id,
        message_id,
        tool_name: row.try_get("tool_name")?,
        sanitized_args_json: row.try_get("args_json")?,
        result_summary: row.try_get("result_json")?,
        error_text: row.try_get("error_text")?,
        duration_ms: row.try_get("duration_ms")?,
        status: ToolExecutionStatus::from_db_str(&row.try_get::<String, _>("status")?),
        created_at,
    })
}
