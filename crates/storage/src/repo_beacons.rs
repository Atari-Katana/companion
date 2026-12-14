//! Transactional SQLite repository for Attention Beacons, immutable audit events, and rules.
//!
//! 1. Responsibility: Persists `attention_beacons`, atomic `beacon_events` transitions, and `beacon_rules`.
//! 2. Why it exists: Enforces unique open `dedup_key`, atomic audit trails, and scope-indexed queries.
//! 3. Architectural boundaries: Infrastructure repository over `Database`; delegates decoding to `repo_beacons_codec`.
//! 4. Dependencies: `sqlx`, `serde_json`, `chrono`, `uuid`, `dreadnought-core`, `crate::{Database,StorageError}`.
//! 5. Relationships: Owned by `BeaconService` in `crates/beacons`.

use chrono::{DateTime, Utc};
use dreadnought_core::{Beacon, BeaconEvent, BeaconId, BeaconRule, PersonaId};
use sqlx::Row;

use crate::error::StorageError;
use crate::pool::Database;
use crate::repo_beacons_codec::{decode_beacon_row, decode_event_row, decode_rule_row};

const SELECT_BEACON_COLS: &str = "id, scope_key, kind_key, kind_json, severity, state_kind, state_json, \
     salience, dedup_key, title, summary, source_ref_json, created_at, updated_at, expires_at, \
     escalation_count, inject_into_context";

/// SQLite repository managing `attention_beacons`, `beacon_events`, and `beacon_rules`.
#[derive(Debug, Clone)]
pub struct BeaconRepository {
    db: Database,
}

impl BeaconRepository {
    /// Creates a repository backed by `db`.
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    /// Inserts a newly created beacon AND its initial `created -> <state>` audit row atomically.
    pub async fn insert_beacon_tx(
        &self,
        beacon: &Beacon,
        actor: &str,
        reason: &str,
    ) -> Result<(), StorageError> {
        let mut tx = self.db.pool().begin().await?;
        let kind_json =
            serde_json::to_string(&beacon.kind).map_err(|e| StorageError::CorruptData {
                field: "attention_beacons.kind_json",
                details: e.to_string(),
            })?;
        let state_json =
            serde_json::to_string(&beacon.state).map_err(|e| StorageError::CorruptData {
                field: "attention_beacons.state_json",
                details: e.to_string(),
            })?;
        let source_ref_json =
            serde_json::to_string(&beacon.source_ref).map_err(|e| StorageError::CorruptData {
                field: "attention_beacons.source_ref_json",
                details: e.to_string(),
            })?;

        sqlx::query(
            "INSERT INTO attention_beacons (
                id, scope_key, kind_key, kind_json, severity, state_kind, state_json, salience,
                dedup_key, title, summary, source_ref_json, created_at, updated_at, expires_at,
                escalation_count, inject_into_context
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        )
        .bind(beacon.id.to_string())
        .bind(beacon.scope.scope_key())
        .bind(beacon.kind.kind_key())
        .bind(kind_json)
        .bind(beacon.severity.as_i64())
        .bind(beacon.state.state_kind())
        .bind(state_json)
        .bind(f64::from(beacon.salience.value()))
        .bind(&beacon.dedup_key)
        .bind(&beacon.title)
        .bind(&beacon.summary)
        .bind(source_ref_json)
        .bind(beacon.created_at.to_rfc3339())
        .bind(beacon.updated_at.to_rfc3339())
        .bind(beacon.expires_at.map(|d| d.to_rfc3339()))
        .bind(i64::from(beacon.escalation_count))
        .bind(i64::from(beacon.inject_into_context))
        .execute(&mut *tx)
        .await?;

        Self::insert_event_in_tx(
            &mut tx,
            beacon.id,
            "created",
            beacon.state.state_kind(),
            actor,
            reason,
            beacon.created_at,
        )
        .await?;

        tx.commit().await?;
        Ok(())
    }

    /// Atomically persists a validated state transition and appends its immutable audit event.
    pub async fn transition_beacon_tx(
        &self,
        beacon: &Beacon,
        from_state: &str,
        actor: &str,
        reason: &str,
    ) -> Result<(), StorageError> {
        let mut tx = self.db.pool().begin().await?;
        let state_json =
            serde_json::to_string(&beacon.state).map_err(|e| StorageError::CorruptData {
                field: "attention_beacons.state_json",
                details: e.to_string(),
            })?;

        sqlx::query(
            "UPDATE attention_beacons
             SET severity = ?2, state_kind = ?3, state_json = ?4, salience = ?5,
                 title = ?6, summary = ?7, updated_at = ?8, expires_at = ?9, escalation_count = ?10
             WHERE id = ?1",
        )
        .bind(beacon.id.to_string())
        .bind(beacon.severity.as_i64())
        .bind(beacon.state.state_kind())
        .bind(state_json)
        .bind(f64::from(beacon.salience.value()))
        .bind(&beacon.title)
        .bind(&beacon.summary)
        .bind(beacon.updated_at.to_rfc3339())
        .bind(beacon.expires_at.map(|d| d.to_rfc3339()))
        .bind(i64::from(beacon.escalation_count))
        .execute(&mut *tx)
        .await?;

        Self::insert_event_in_tx(
            &mut tx,
            beacon.id,
            from_state,
            beacon.state.state_kind(),
            actor,
            reason,
            beacon.updated_at,
        )
        .await?;

        tx.commit().await?;
        Ok(())
    }

    /// Updates salience/content on an already-open deduplicated beacon without changing lifecycle state.
    pub async fn update_open_beacon(&self, beacon: &Beacon) -> Result<(), StorageError> {
        let kind_json =
            serde_json::to_string(&beacon.kind).map_err(|e| StorageError::CorruptData {
                field: "attention_beacons.kind_json",
                details: e.to_string(),
            })?;
        let state_json =
            serde_json::to_string(&beacon.state).map_err(|e| StorageError::CorruptData {
                field: "attention_beacons.state_json",
                details: e.to_string(),
            })?;
        sqlx::query(
            "UPDATE attention_beacons
             SET kind_json = ?2, severity = ?3, state_kind = ?4, state_json = ?5,
                 salience = ?6, title = ?7, summary = ?8, updated_at = ?9, expires_at = ?10,
                 escalation_count = ?11, inject_into_context = ?12
             WHERE id = ?1",
        )
        .bind(beacon.id.to_string())
        .bind(kind_json)
        .bind(beacon.severity.as_i64())
        .bind(beacon.state.state_kind())
        .bind(state_json)
        .bind(f64::from(beacon.salience.value()))
        .bind(&beacon.title)
        .bind(&beacon.summary)
        .bind(beacon.updated_at.to_rfc3339())
        .bind(beacon.expires_at.map(|d| d.to_rfc3339()))
        .bind(i64::from(beacon.escalation_count))
        .bind(i64::from(beacon.inject_into_context))
        .execute(self.db.pool())
        .await?;
        Ok(())
    }

    async fn insert_event_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        beacon_id: BeaconId,
        from_state: &str,
        to_state: &str,
        actor: &str,
        reason: &str,
        timestamp: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO beacon_events (event_id, beacon_id, from_state, to_state, actor, reason, timestamp)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(beacon_id.to_string())
        .bind(from_state)
        .bind(to_state)
        .bind(actor)
        .bind(reason)
        .bind(timestamp.to_rfc3339())
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Loads one beacon by ID.
    pub async fn get_beacon(&self, id: BeaconId) -> Result<Option<Beacon>, StorageError> {
        let sql = format!("SELECT {SELECT_BEACON_COLS} FROM attention_beacons WHERE id = ?1");
        let row = sqlx::query(&sql)
            .bind(id.to_string())
            .fetch_optional(self.db.pool())
            .await?;
        row.as_ref().map(decode_beacon_row).transpose()
    }

    /// Looks up an open (`active`, `acknowledged`, `snoozed`) beacon sharing `dedup_key`.
    pub async fn find_open_by_dedup_key(
        &self,
        dedup_key: &str,
    ) -> Result<Option<Beacon>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_BEACON_COLS} FROM attention_beacons
             WHERE dedup_key = ?1 AND state_kind IN ('active', 'acknowledged', 'snoozed')
             LIMIT 1"
        );
        let row = sqlx::query(&sql)
            .bind(dedup_key)
            .fetch_optional(self.db.pool())
            .await?;
        row.as_ref().map(decode_beacon_row).transpose()
    }

    /// Lists beacons visible to `persona_id` (both `global` and `persona:<id>`), ordered by `salience DESC`.
    pub async fn list_for_scope(
        &self,
        persona_id: Option<PersonaId>,
        include_terminal: bool,
    ) -> Result<Vec<Beacon>, StorageError> {
        let scope_filter = persona_id.map(|p| format!("persona:{p}"));
        let sql = if include_terminal {
            format!(
                "SELECT {SELECT_BEACON_COLS} FROM attention_beacons
                 WHERE (?1 IS NULL OR scope_key = 'global' OR scope_key = ?1)
                 ORDER BY salience DESC, updated_at DESC
                 LIMIT 200"
            )
        } else {
            format!(
                "SELECT {SELECT_BEACON_COLS} FROM attention_beacons
                 WHERE state_kind IN ('active', 'acknowledged', 'snoozed')
                   AND (?1 IS NULL OR scope_key = 'global' OR scope_key = ?1)
                 ORDER BY salience DESC, updated_at DESC"
            )
        };
        let rows = sqlx::query(&sql)
            .bind(scope_filter)
            .fetch_all(self.db.pool())
            .await?;
        rows.iter().map(decode_beacon_row).collect()
    }

    /// Lists all non-terminal beacons across all scopes (for heartbeat maintenance & startup reconciliation).
    pub async fn list_open_all(&self) -> Result<Vec<Beacon>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_BEACON_COLS} FROM attention_beacons
             WHERE state_kind IN ('active', 'acknowledged', 'snoozed')
             ORDER BY updated_at ASC"
        );
        let rows = sqlx::query(&sql).fetch_all(self.db.pool()).await?;
        rows.iter().map(decode_beacon_row).collect()
    }

    /// Returns chronological audit log events for `beacon_id`.
    pub async fn list_events(&self, beacon_id: BeaconId) -> Result<Vec<BeaconEvent>, StorageError> {
        let rows = sqlx::query(
            "SELECT event_id, beacon_id, from_state, to_state, actor, reason, timestamp
             FROM beacon_events
             WHERE beacon_id = ?1
             ORDER BY timestamp ASC, rowid ASC",
        )
        .bind(beacon_id.to_string())
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_event_row).collect()
    }

    /// Returns the most recent `updated_at` timestamp among terminal beacons of `kind_key` (for cooldown gating).
    pub async fn last_terminal_timestamp(
        &self,
        kind_key: &str,
    ) -> Result<Option<DateTime<Utc>>, StorageError> {
        let row = sqlx::query(
            "SELECT updated_at FROM attention_beacons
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
        let dt = DateTime::parse_from_rfc3339(&raw)
            .map(|d| d.with_timezone(&Utc))
            .map_err(|e| StorageError::CorruptData {
                field: "attention_beacons.updated_at",
                details: e.to_string(),
            })?;
        Ok(Some(dt))
    }

    /// Computes `[0.0, 1.0]` dismiss ratio over past beacons of `kind_key` for salience interaction dampening.
    pub async fn dismiss_ratio(&self, kind_key: &str) -> Result<f32, StorageError> {
        let row = sqlx::query(
            "SELECT
                COUNT(*) AS total,
                COALESCE(SUM(CASE WHEN state_kind = 'dismissed' THEN 1 ELSE 0 END), 0) AS dismissed
             FROM attention_beacons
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
    pub async fn list_rules(&self) -> Result<Vec<BeaconRule>, StorageError> {
        let rows = sqlx::query(
            "SELECT kind_key, enabled, min_severity, cooldown_secs, quiet_hours_bypass, inject_into_context
             FROM beacon_rules
             ORDER BY kind_key ASC",
        )
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_rule_row).collect()
    }

    /// Loads rule for `kind_key` or returns `BeaconRule::default_for_kind(kind_key)`.
    pub async fn load_or_default_rule(&self, kind_key: &str) -> Result<BeaconRule, StorageError> {
        let row = sqlx::query(
            "SELECT kind_key, enabled, min_severity, cooldown_secs, quiet_hours_bypass, inject_into_context
             FROM beacon_rules
             WHERE kind_key = ?1",
        )
        .bind(kind_key)
        .fetch_optional(self.db.pool())
        .await?;

        match row {
            Some(ref r) => decode_rule_row(r),
            None => Ok(BeaconRule::default_for_kind(kind_key)),
        }
    }

    /// Inserts or updates a per-kind beacon rule.
    pub async fn upsert_rule(&self, rule: &BeaconRule) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT OR REPLACE INTO beacon_rules (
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
