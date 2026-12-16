//! SQLite row decoding helpers for Signals, audit events, and rules.
//!
//! 1. Responsibility: Decodes `signals`, `signal_events`, and `signal_rules` rows into domain structs.
//! 2. Why it exists: Keeps `repo_signals.rs` concise and well under the 500-line ceiling.
//! 3. Architectural boundaries: Private storage submodule.
//! 4. Dependencies: `chrono`, `serde_json`, `sqlx`, `companion-core`, `crate::StorageError`.
//! 5. Relationships: Called solely by `crates/storage/src/repo_signals.rs`.

use chrono::{DateTime, Utc};
use companion_core::{
    SalienceScore, Signal, SignalEvent, SignalId, SignalKind, SignalRule, SignalScope,
    SignalSeverity, SignalState, SourceRef,
};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::error::StorageError;

pub(crate) fn parse_dt(raw: &str, field: &'static str) -> Result<DateTime<Utc>, StorageError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| StorageError::CorruptData {
            field,
            details: e.to_string(),
        })
}

pub(crate) fn encode_json<T: serde::Serialize>(
    val: &T,
    field: &'static str,
) -> Result<String, StorageError> {
    serde_json::to_string(val).map_err(|e| StorageError::CorruptData {
        field,
        details: e.to_string(),
    })
}

pub(crate) fn decode_signal_row(row: &SqliteRow) -> Result<Signal, StorageError> {
    let id = row
        .try_get::<String, _>("id")?
        .parse::<SignalId>()
        .map_err(|e| StorageError::CorruptData {
            field: "signals.id",
            details: e.to_string(),
        })?;
    let scope_raw: String = row.try_get("scope_key")?;
    let scope =
        SignalScope::from_scope_key(&scope_raw).ok_or_else(|| StorageError::CorruptData {
            field: "signals.scope_key",
            details: scope_raw.clone(),
        })?;
    let kind_json: String = row.try_get("kind_json")?;
    let kind: SignalKind =
        serde_json::from_str(&kind_json).map_err(|e| StorageError::CorruptData {
            field: "signals.kind_json",
            details: e.to_string(),
        })?;
    let severity = SignalSeverity::from_i64(row.try_get::<i64, _>("severity")?);
    let state_json: String = row.try_get("state_json")?;
    let state: SignalState =
        serde_json::from_str(&state_json).map_err(|e| StorageError::CorruptData {
            field: "signals.state_json",
            details: e.to_string(),
        })?;
    let salience = SalienceScore::new(row.try_get::<f64, _>("salience")? as f32);
    let source_ref_json: String = row.try_get("source_ref_json")?;
    let source_ref: SourceRef =
        serde_json::from_str(&source_ref_json).map_err(|e| StorageError::CorruptData {
            field: "signals.source_ref_json",
            details: e.to_string(),
        })?;
    let created_at = parse_dt(
        &row.try_get::<String, _>("created_at")?,
        "signals.created_at",
    )?;
    let updated_at = parse_dt(
        &row.try_get::<String, _>("updated_at")?,
        "signals.updated_at",
    )?;
    let expires_at = row
        .try_get::<Option<String>, _>("expires_at")?
        .map(|s| parse_dt(&s, "signals.expires_at"))
        .transpose()?;

    Ok(Signal {
        id,
        scope,
        kind,
        severity,
        state,
        salience,
        dedup_key: row.try_get("dedup_key")?,
        title: row.try_get("title")?,
        summary: row.try_get("summary")?,
        source_ref,
        created_at,
        updated_at,
        expires_at,
        escalation_count: u32::try_from(row.try_get::<i64, _>("escalation_count")?.max(0))
            .unwrap_or(u32::MAX),
        inject_into_context: row.try_get::<i64, _>("inject_into_context")? != 0,
    })
}

pub(crate) fn decode_event_row(row: &SqliteRow) -> Result<SignalEvent, StorageError> {
    let signal_id = row
        .try_get::<String, _>("signal_id")?
        .parse::<SignalId>()
        .map_err(|e| StorageError::CorruptData {
            field: "signal_events.signal_id",
            details: e.to_string(),
        })?;
    let timestamp = parse_dt(
        &row.try_get::<String, _>("timestamp")?,
        "signal_events.timestamp",
    )?;
    Ok(SignalEvent {
        event_id: row.try_get("event_id")?,
        signal_id,
        from_state: row.try_get("from_state")?,
        to_state: row.try_get("to_state")?,
        actor: row.try_get("actor")?,
        reason: row.try_get("reason")?,
        timestamp,
    })
}

pub(crate) fn decode_rule_row(row: &SqliteRow) -> Result<SignalRule, StorageError> {
    Ok(SignalRule {
        kind_key: row.try_get("kind_key")?,
        enabled: row.try_get::<i64, _>("enabled")? != 0,
        min_severity: SignalSeverity::from_i64(row.try_get::<i64, _>("min_severity")?),
        cooldown_secs: row.try_get::<i64, _>("cooldown_secs")?,
        quiet_hours_bypass: row.try_get::<i64, _>("quiet_hours_bypass")? != 0,
        inject_into_context: row.try_get::<i64, _>("inject_into_context")? != 0,
    })
}
