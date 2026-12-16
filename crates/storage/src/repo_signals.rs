//! Transactional SQLite repository for Signals, immutable audit events, and rules.
//!
//! 1. Responsibility: Persists `signals`, atomic `signal_events` transitions, and `signal_rules`.
//! 2. Why it exists: Enforces unique open `dedup_key`, atomic audit trails, and scope-indexed queries.
//! 3. Architectural boundaries: Infrastructure repository over `Database`; delegates decoding to `repo_signals_codec`.
//! 4. Dependencies: `sqlx`, `serde_json`, `chrono`, `uuid`, `companion-core`, `crate::{Database,StorageError}`.
//! 5. Relationships: Owned by `SignalService` in `crates/signals`.

use chrono::{DateTime, Utc};
use companion_core::{PersonaId, Signal, SignalEvent, SignalId, SignalRule, SignalScope};
use sqlx::Row;

use crate::error::StorageError;
use crate::pool::Database;
use crate::repo_signals_codec::{
    decode_event_row, decode_rule_row, decode_signal_row, encode_json, parse_dt,
};

const SELECT_SIGNAL_COLS: &str = "id, scope_key, kind_key, kind_json, severity, state_kind, state_json, \
     salience, dedup_key, title, summary, source_ref_json, created_at, updated_at, expires_at, \
     escalation_count, inject_into_context";

/// SQLite repository managing `signals`, `signal_events`, and `signal_rules`.
#[derive(Debug, Clone)]
pub struct SignalRepository {
    db: Database,
}

impl SignalRepository {
    /// Creates a repository backed by `db`.
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    /// Inserts a newly created signal AND its initial `created -> <state>` audit row atomically.
    pub async fn insert_signal_tx(
        &self,
        signal: &Signal,
        actor: &str,
        reason: &str,
    ) -> Result<(), StorageError> {
        let mut tx = self.db.pool().begin().await?;
        let kind_json = encode_json(&signal.kind, "signals.kind_json")?;
        let state_json = encode_json(&signal.state, "signals.state_json")?;
        let source_ref_json = encode_json(&signal.source_ref, "signals.source_ref_json")?;

        sqlx::query(
            "INSERT INTO signals (
                id, scope_key, kind_key, kind_json, severity, state_kind, state_json, salience,
                dedup_key, title, summary, source_ref_json, created_at, updated_at, expires_at,
                escalation_count, inject_into_context
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        )
        .bind(signal.id.to_string())
        .bind(signal.scope.scope_key())
        .bind(signal.kind.kind_key())
        .bind(kind_json)
        .bind(signal.severity.as_i64())
        .bind(signal.state.state_kind())
        .bind(state_json)
        .bind(f64::from(signal.salience.value()))
        .bind(&signal.dedup_key)
        .bind(&signal.title)
        .bind(&signal.summary)
        .bind(source_ref_json)
        .bind(signal.created_at.to_rfc3339())
        .bind(signal.updated_at.to_rfc3339())
        .bind(signal.expires_at.map(|d| d.to_rfc3339()))
        .bind(i64::from(signal.escalation_count))
        .bind(i64::from(signal.inject_into_context))
        .execute(&mut *tx)
        .await?;

        Self::insert_event_in_tx(
            &mut tx,
            signal.id,
            "created",
            signal.state.state_kind(),
            actor,
            reason,
            signal.created_at,
        )
        .await?;

        tx.commit().await?;
        Ok(())
    }

    /// Atomically persists a validated state transition and appends its immutable audit event.
    pub async fn transition_signal_tx(
        &self,
        signal: &Signal,
        from_state: &str,
        actor: &str,
        reason: &str,
    ) -> Result<(), StorageError> {
        let mut tx = self.db.pool().begin().await?;
        let kind_json = encode_json(&signal.kind, "signals.kind_json")?;
        let state_json = encode_json(&signal.state, "signals.state_json")?;

        sqlx::query(
            "UPDATE signals
             SET kind_key = ?2, kind_json = ?3, severity = ?4, state_kind = ?5, state_json = ?6,
                 salience = ?7, title = ?8, summary = ?9, updated_at = ?10, expires_at = ?11,
                 escalation_count = ?12, inject_into_context = ?13
             WHERE id = ?1",
        )
        .bind(signal.id.to_string())
        .bind(signal.kind.kind_key())
        .bind(kind_json)
        .bind(signal.severity.as_i64())
        .bind(signal.state.state_kind())
        .bind(state_json)
        .bind(f64::from(signal.salience.value()))
        .bind(&signal.title)
        .bind(&signal.summary)
        .bind(signal.updated_at.to_rfc3339())
        .bind(signal.expires_at.map(|d| d.to_rfc3339()))
        .bind(i64::from(signal.escalation_count))
        .bind(i64::from(signal.inject_into_context))
        .execute(&mut *tx)
        .await?;

        Self::insert_event_in_tx(
            &mut tx,
            signal.id,
            from_state,
            signal.state.state_kind(),
            actor,
            reason,
            signal.updated_at,
        )
        .await?;

        tx.commit().await?;
        Ok(())
    }

    /// Updates salience/content on an already-open deduplicated signal without changing lifecycle state.
    pub async fn update_open_signal(&self, signal: &Signal) -> Result<(), StorageError> {
        let kind_json = encode_json(&signal.kind, "signals.kind_json")?;
        let state_json = encode_json(&signal.state, "signals.state_json")?;
        sqlx::query(
            "UPDATE signals
             SET kind_json = ?2, severity = ?3, state_kind = ?4, state_json = ?5,
                 salience = ?6, title = ?7, summary = ?8, updated_at = ?9, expires_at = ?10,
                 escalation_count = ?11, inject_into_context = ?12
             WHERE id = ?1",
        )
        .bind(signal.id.to_string())
        .bind(kind_json)
        .bind(signal.severity.as_i64())
        .bind(signal.state.state_kind())
        .bind(state_json)
        .bind(f64::from(signal.salience.value()))
        .bind(&signal.title)
        .bind(&signal.summary)
        .bind(signal.updated_at.to_rfc3339())
        .bind(signal.expires_at.map(|d| d.to_rfc3339()))
        .bind(i64::from(signal.escalation_count))
        .bind(i64::from(signal.inject_into_context))
        .execute(self.db.pool())
        .await?;
        Ok(())
    }

    async fn insert_event_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        signal_id: SignalId,
        from_state: &str,
        to_state: &str,
        actor: &str,
        reason: &str,
        timestamp: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO signal_events (event_id, signal_id, from_state, to_state, actor, reason, timestamp)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(signal_id.to_string())
        .bind(from_state)
        .bind(to_state)
        .bind(actor)
        .bind(reason)
        .bind(timestamp.to_rfc3339())
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Loads one signal by ID.
    pub async fn get_signal(&self, id: SignalId) -> Result<Option<Signal>, StorageError> {
        let sql = format!("SELECT {SELECT_SIGNAL_COLS} FROM signals WHERE id = ?1");
        let row = sqlx::query(&sql)
            .bind(id.to_string())
            .fetch_optional(self.db.pool())
            .await?;
        row.as_ref().map(decode_signal_row).transpose()
    }

    /// Looks up an open (`active`, `acknowledged`, `snoozed`) signal sharing `dedup_key`.
    pub async fn find_open_by_dedup_key(
        &self,
        dedup_key: &str,
    ) -> Result<Option<Signal>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_SIGNAL_COLS} FROM signals
             WHERE dedup_key = ?1 AND state_kind IN ('active', 'acknowledged', 'snoozed')
             LIMIT 1"
        );
        let row = sqlx::query(&sql)
            .bind(dedup_key)
            .fetch_optional(self.db.pool())
            .await?;
        row.as_ref().map(decode_signal_row).transpose()
    }

    /// Looks up an open (`active`, `acknowledged`, `snoozed`) signal strictly partitioned by `(scope, dedup_key)`.
    pub async fn find_open_by_scope_and_dedup_key(
        &self,
        scope: SignalScope,
        dedup_key: &str,
    ) -> Result<Option<Signal>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_SIGNAL_COLS} FROM signals
             WHERE scope_key = ?1 AND dedup_key = ?2
               AND state_kind IN ('active', 'acknowledged', 'snoozed')
             LIMIT 1"
        );
        let row = sqlx::query(&sql)
            .bind(scope.scope_key())
            .bind(dedup_key)
            .fetch_optional(self.db.pool())
            .await?;
        row.as_ref().map(decode_signal_row).transpose()
    }

    /// Lists signals visible to `persona_id` (`global` only when `None`, or `global | persona:<id>` when `Some`), ordered by `salience DESC`.
    pub async fn list_for_scope(
        &self,
        persona_id: Option<PersonaId>,
        include_terminal: bool,
    ) -> Result<Vec<Signal>, StorageError> {
        let scope_clause = if persona_id.is_some() {
            "(scope_key = 'global' OR scope_key = ?1)"
        } else {
            "scope_key = 'global'"
        };
        let sql = if include_terminal {
            format!(
                "SELECT {SELECT_SIGNAL_COLS} FROM signals
                 WHERE {scope_clause}
                 ORDER BY salience DESC, updated_at DESC
                 LIMIT 200"
            )
        } else {
            format!(
                "SELECT {SELECT_SIGNAL_COLS} FROM signals
                 WHERE state_kind IN ('active', 'acknowledged', 'snoozed')
                   AND {scope_clause}
                 ORDER BY salience DESC, updated_at DESC"
            )
        };
        let mut query = sqlx::query(&sql);
        if let Some(pid) = persona_id {
            query = query.bind(format!("persona:{pid}"));
        }
        let rows = query.fetch_all(self.db.pool()).await?;
        rows.iter().map(decode_signal_row).collect()
    }

    /// Lists all non-terminal signals across all scopes (for heartbeat maintenance & startup reconciliation).
    pub async fn list_open_all(&self) -> Result<Vec<Signal>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_SIGNAL_COLS} FROM signals
             WHERE state_kind IN ('active', 'acknowledged', 'snoozed')
             ORDER BY updated_at ASC"
        );
        let rows = sqlx::query(&sql).fetch_all(self.db.pool()).await?;
        rows.iter().map(decode_signal_row).collect()
    }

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

    /// Returns the most recent `updated_at` timestamp among terminal signals of `kind_key` (for cooldown gating).
    pub async fn last_terminal_timestamp(
        &self,
        kind_key: &str,
    ) -> Result<Option<DateTime<Utc>>, StorageError> {
        let row = sqlx::query(
            "SELECT updated_at FROM signals
             WHERE kind_key = ?1 AND state_kind IN ('resolved', 'dismissed', 'expired')
             ORDER BY updated_at DESC
             LIMIT 1",
        )
        .bind(kind_key)
        .fetch_optional(self.db.pool())
        .await?;

        let Some(r) = row else {
            return Ok(None);
        };
        let raw: String = r.try_get("updated_at")?;
        Ok(Some(parse_dt(&raw, "signals.updated_at")?))
    }

    /// Returns the most recent `updated_at` among terminal signals scoped to `(scope, kind_key)`.
    pub async fn last_terminal_for_scope_and_kind(
        &self,
        scope: SignalScope,
        kind_key: &str,
    ) -> Result<Option<DateTime<Utc>>, StorageError> {
        let row = sqlx::query(
            "SELECT updated_at FROM signals
             WHERE scope_key = ?1 AND kind_key = ?2
               AND state_kind IN ('resolved', 'dismissed', 'expired')
             ORDER BY updated_at DESC
             LIMIT 1",
        )
        .bind(scope.scope_key())
        .bind(kind_key)
        .fetch_optional(self.db.pool())
        .await?;
        let Some(r) = row else {
            return Ok(None);
        };
        let raw: String = r.try_get("updated_at")?;
        Ok(Some(parse_dt(&raw, "signals.updated_at")?))
    }

    /// Returns the most recent terminal signal matching `(scope, dedup_key)`.
    pub async fn latest_terminal_for_scope_and_dedup(
        &self,
        scope: SignalScope,
        dedup_key: &str,
    ) -> Result<Option<Signal>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_SIGNAL_COLS} FROM signals
             WHERE scope_key = ?1 AND dedup_key = ?2
               AND state_kind IN ('resolved', 'dismissed', 'expired')
             ORDER BY updated_at DESC
             LIMIT 1"
        );
        let row = sqlx::query(&sql)
            .bind(scope.scope_key())
            .bind(dedup_key)
            .fetch_optional(self.db.pool())
            .await?;
        row.as_ref().map(decode_signal_row).transpose()
    }

    /// Computes `[0.0, 1.0]` dismiss ratio over past signals of `kind_key` for salience interaction dampening.
    pub async fn dismiss_ratio(&self, kind_key: &str) -> Result<f32, StorageError> {
        let row = sqlx::query(
            "SELECT
                COUNT(*) AS total,
                COALESCE(SUM(CASE WHEN state_kind = 'dismissed' THEN 1 ELSE 0 END), 0) AS dismissed
             FROM signals
             WHERE kind_key = ?1",
        )
        .bind(kind_key)
        .fetch_one(self.db.pool())
        .await?;

        let total: i64 = row.try_get("total")?;
        let dismissed: i64 = row.try_get("dismissed")?;
        if total < 3 {
            return Ok(0.0);
        }
        Ok((dismissed as f32 / total as f32).clamp(0.0, 1.0))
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
