//! Transactional SQLite repository for Chain of Verification provenance reports.
//!
//! 1. Responsibility: Persists and retrieves `VerificationReport` rows tied to assistant messages.
//! 2. Why it exists: Preserves questions, evidence sources, and discrepancies across app restarts.
//! 3. Architectural boundaries: Infrastructure repository; only SQLite persistence logic.
//! 4. Dependencies: `sqlx`, `serde_json`, `companion-core`, `crate::{error,pool}`.
//! 5. Relationships: Written in `crates/app` after CoV finishes; loaded on thread hydration.

use companion_core::{ConversationId, MessageId, VerificationReport};
use sqlx::Row;

use crate::error::StorageError;
use crate::pool::Database;

/// SQLite repository managing `message_verifications`.
#[derive(Debug, Clone)]
pub struct VerifyRepository {
    db: Database,
}

impl VerifyRepository {
    /// Creates a repository backed by `db`.
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    /// Saves or replaces the [`VerificationReport`] for `report.message_id`.
    pub async fn save_report(&self, report: &VerificationReport) -> Result<(), StorageError> {
        let questions_json =
            serde_json::to_string(&report.qa_items).map_err(|e| StorageError::CorruptData {
                field: "message_verifications.questions_json",
                details: e.to_string(),
            })?;
        let evidence_refs: Vec<Vec<String>> = report
            .qa_items
            .iter()
            .map(|qa| qa.evidence_sources.clone())
            .collect();
        let evidence_json =
            serde_json::to_string(&evidence_refs).map_err(|e| StorageError::CorruptData {
                field: "message_verifications.evidence_json",
                details: e.to_string(),
            })?;
        let discrepancies_json = serde_json::to_string(&report.discrepancies).map_err(|e| {
            StorageError::CorruptData {
                field: "message_verifications.discrepancies_json",
                details: e.to_string(),
            }
        })?;
        let report_json = serde_json::to_string(report).map_err(|e| StorageError::CorruptData {
            field: "message_verifications.report_json",
            details: e.to_string(),
        })?;

        sqlx::query(
            "INSERT OR REPLACE INTO message_verifications (
                message_id, questions_json, evidence_json, discrepancies_json,
                revised, report_json, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(report.message_id.to_string())
        .bind(questions_json)
        .bind(evidence_json)
        .bind(discrepancies_json)
        .bind(i64::from(report.was_revised))
        .bind(report_json)
        .bind(report.created_at.to_rfc3339())
        .execute(self.db.pool())
        .await?;
        Ok(())
    }

    /// Retrieves a [`VerificationReport`] for a specific message.
    pub async fn get_report(
        &self,
        message_id: MessageId,
    ) -> Result<Option<VerificationReport>, StorageError> {
        let row =
            sqlx::query("SELECT report_json FROM message_verifications WHERE message_id = ?1")
                .bind(message_id.to_string())
                .fetch_optional(self.db.pool())
                .await?;
        row.and_then(|r| {
            let raw: String = match r.try_get("report_json") {
                Ok(v) => v,
                Err(e) => return Some(Err(StorageError::from(e))),
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed == "{}" {
                return None;
            }
            Some(
                serde_json::from_str::<VerificationReport>(trimmed).map_err(|e| {
                    StorageError::CorruptData {
                        field: "message_verifications.report_json",
                        details: e.to_string(),
                    }
                }),
            )
        })
        .transpose()
    }

    /// Loads all [`VerificationReport`] rows attached to messages in `conversation_id`.
    pub async fn list_reports_for_conversation(
        &self,
        conversation_id: ConversationId,
    ) -> Result<Vec<VerificationReport>, StorageError> {
        let rows = sqlx::query(
            "SELECT mv.report_json
             FROM message_verifications mv
             INNER JOIN messages m ON m.id = mv.message_id
             WHERE m.conversation_id = ?1
             ORDER BY mv.created_at ASC",
        )
        .bind(conversation_id.to_string())
        .fetch_all(self.db.pool())
        .await?;
        rows.into_iter()
            .filter_map(|r| {
                let raw: String = r.try_get("report_json").ok()?;
                if raw == "{}" {
                    return None;
                }
                Some(
                    serde_json::from_str::<VerificationReport>(&raw).map_err(|e| {
                        StorageError::CorruptData {
                            field: "message_verifications.report_json",
                            details: e.to_string(),
                        }
                    }),
                )
            })
            .collect()
    }
}
