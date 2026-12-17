//! Secondary read/rule queries for [`SignalRepository`] (`signal_events` and `signal_rules`).
//!
//! 1. Responsibility: Implements audit event listing and per-kind rule CRUD on `SignalRepository`.
//! 2. Why it exists: Keeps `repo_signals.rs` concise and well under the 500-line ceiling.
//! 3. Architectural boundaries: Private storage submodule sharing `SignalRepository`.
//! 4. Dependencies: `sqlx`, `companion-core`, `crate::{Database,StorageError,repo_signals_codec}`.
//! 5. Relationships: Complement to `crates/storage/src/repo_signals.rs`.

use companion_core::{SignalEvent, SignalId, SignalRule};

use crate::error::StorageError;
use crate::repo_signals::SignalRepository;
use crate::repo_signals_codec::{decode_event_row, decode_rule_row};

impl SignalRepository {
    /// Returns chronological audit log events for `signal_id`.
    pub async fn list_events(&self, signal_id: SignalId) -> Result<Vec<SignalEvent>, StorageError> {
        let rows = sqlx::query(
            "SELECT event_id, signal_id, from_state, to_state, actor, reason, timestamp
             FROM signal_events
             WHERE signal_id = ?1
             ORDER BY timestamp ASC, rowid ASC",
        )
        .bind(signal_id.to_string())
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_event_row).collect()
    }

    /// Fetches all persisted per-kind rules.
    pub async fn list_rules(&self) -> Result<Vec<SignalRule>, StorageError> {
        let rows = sqlx::query(
            "SELECT kind_key, enabled, min_severity, cooldown_secs, quiet_hours_bypass, inject_into_context
             FROM signal_rules
             ORDER BY kind_key ASC",
        )
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_rule_row).collect()
    }

    /// Loads rule for `kind_key` or returns `SignalRule::default_for_kind(kind_key)`.
    pub async fn load_or_default_rule(&self, kind_key: &str) -> Result<SignalRule, StorageError> {
        let row = sqlx::query(
            "SELECT kind_key, enabled, min_severity, cooldown_secs, quiet_hours_bypass, inject_into_context
             FROM signal_rules
             WHERE kind_key = ?1",
        )
        .bind(kind_key)
        .fetch_optional(self.db.pool())
        .await?;

        match row {
            Some(ref r) => decode_rule_row(r),
            None => Ok(SignalRule::default_for_kind(kind_key)),
        }
    }

    /// Inserts or updates a per-kind signal rule.
    pub async fn upsert_rule(&self, rule: &SignalRule) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT OR REPLACE INTO signal_rules (
                kind_key, enabled, min_severity, cooldown_secs, quiet_hours_bypass, inject_into_context
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(&rule.kind_key)
        .bind(i64::from(rule.enabled))
        .bind(rule.min_severity.as_i64())
        .bind(rule.cooldown_secs)
        .bind(i64::from(rule.quiet_hours_bypass))
        .bind(i64::from(rule.inject_into_context))
        .execute(self.db.pool())
        .await?;
        Ok(())
    }
}
