//! SQLite row decoding helpers for MGI provenance, transitions, evidence links, and conflicts.

use std::str::FromStr;

use chrono::{DateTime, Utc};
use companion_core::{
    AuthorityTier, ConfidenceSource, ConflictKind, ConflictStatus, ConversationId,
    EPISTEMIC_SCHEMA_VERSION, EpistemicStatus, ExtractionMethod, MemoryConflictRecord,
    MemoryEvidenceLink, MemoryEvidenceRelation, MemoryProvenanceRecord, MemoryTransitionKind,
    MemoryTransitionRecord, MessageId, PersonaId, TemporalValidityKind,
};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;
use uuid::Uuid;

use crate::error::StorageError;

pub(crate) fn parse_dt(raw: &str, field: &'static str) -> Result<DateTime<Utc>, StorageError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| StorageError::CorruptData {
            field,
            details: e.to_string(),
        })
}

pub(crate) fn parse_opt_dt(
    raw: Option<String>,
    field: &'static str,
) -> Result<Option<DateTime<Utc>>, StorageError> {
    raw.filter(|s| !s.trim().is_empty())
        .map(|s| parse_dt(&s, field))
        .transpose()
}

pub(crate) fn parse_uuid(raw: &str, field: &'static str) -> Result<Uuid, StorageError> {
    Uuid::parse_str(raw.trim()).map_err(|e| StorageError::CorruptData {
        field,
        details: e.to_string(),
    })
}

pub(crate) fn parse_opt_id<T: FromStr>(
    raw: Option<String>,
    field: &'static str,
) -> Result<Option<T>, StorageError>
where
    <T as FromStr>::Err: std::fmt::Display,
{
    raw.filter(|s| !s.trim().is_empty())
        .map(|s| {
            s.trim()
                .parse::<T>()
                .map_err(|e| StorageError::CorruptData {
                    field,
                    details: e.to_string(),
                })
        })
        .transpose()
}

pub(crate) fn canonical_pair(a: Uuid, b: Uuid) -> (Uuid, Uuid) {
    if a <= b { (a, b) } else { (b, a) }
}

pub(crate) fn decode_provenance_row(
    row: &SqliteRow,
) -> Result<MemoryProvenanceRecord, StorageError> {
    let fact_id = parse_uuid(
        &row.try_get::<String, _>("fact_id")?,
        "memory_fact_provenance.fact_id",
    )?;
    let epistemic_raw: String = row.try_get("epistemic_status")?;
    let epistemic_status =
        EpistemicStatus::parse(&epistemic_raw).ok_or_else(|| StorageError::CorruptData {
            field: "memory_fact_provenance.epistemic_status",
            details: epistemic_raw,
        })?;
    let authority_tier = AuthorityTier::from_i64(row.try_get::<i64, _>("authority_tier")?);
    let confidence = row
        .try_get::<Option<f64>, _>("confidence")?
        .map(|v| v as f32);
    let base_confidence = row.try_get::<f64, _>("base_confidence")? as f32;
    let conf_src_raw: String = row.try_get("confidence_source")?;
    let confidence_source =
        ConfidenceSource::parse(&conf_src_raw).unwrap_or(ConfidenceSource::LegacyUnrated);
    let method_raw: String = row.try_get("extraction_method")?;
    let extraction_method =
        ExtractionMethod::parse(&method_raw).unwrap_or(ExtractionMethod::LegacyBackfill);
    let evidence_raw: String = row.try_get("supporting_evidence_ids_json")?;
    let supporting_evidence_ids: Vec<String> =
        serde_json::from_str(&evidence_raw).map_err(|e| StorageError::CorruptData {
            field: "memory_fact_provenance.supporting_evidence_ids_json",
            details: e.to_string(),
        })?;
    let tv_raw: String = row.try_get("temporal_validity_kind")?;
    let temporal_validity_kind = TemporalValidityKind::parse(&tv_raw).unwrap_or_default();

    let mut rec = MemoryProvenanceRecord {
        schema_version: row
            .try_get::<i64, _>("schema_version")?
            .try_into()
            .unwrap_or(EPISTEMIC_SCHEMA_VERSION),
        fact_id,
        epistemic_status,
        authority_tier,
        confidence,
        base_confidence,
        confidence_source,
        source_conversation_id: parse_opt_id::<ConversationId>(
            row.try_get("source_conversation_id")?,
            "memory_fact_provenance.source_conversation_id",
        )?,
        source_message_id: parse_opt_id::<MessageId>(
            row.try_get("source_message_id")?,
            "memory_fact_provenance.source_message_id",
        )?,
        source_persona_id: parse_opt_id::<PersonaId>(
            row.try_get("source_persona_id")?,
            "memory_fact_provenance.source_persona_id",
        )?,
        source_timestamp: parse_opt_dt(
            row.try_get("source_timestamp")?,
            "memory_fact_provenance.source_timestamp",
        )?,
        source_quote_or_ref: row.try_get("source_quote_or_ref")?,
        extracted_at: parse_dt(
            &row.try_get::<String, _>("extracted_at")?,
            "memory_fact_provenance.extracted_at",
        )?,
        extraction_method,
        supporting_evidence_ids,
        legacy_unverified: row.try_get::<i64, _>("legacy_unverified")? != 0,
        temporal_validity_kind,
        summarized_at: parse_opt_dt(
            row.try_get("summarized_at")?,
            "memory_fact_provenance.summarized_at",
        )?,
        last_decayed_at: parse_opt_dt(
            row.try_get("last_decayed_at")?,
            "memory_fact_provenance.last_decayed_at",
        )?,
        invalidation_reason: row.try_get("invalidation_reason")?,
    };
    rec.validate_and_normalize();
    Ok(rec)
}

pub(crate) fn decode_evidence_link_row(
    row: &SqliteRow,
) -> Result<MemoryEvidenceLink, StorageError> {
    let rel_raw: String = row.try_get("relation")?;
    let relation =
        MemoryEvidenceRelation::parse(&rel_raw).ok_or_else(|| StorageError::CorruptData {
            field: "memory_evidence_links.relation",
            details: rel_raw,
        })?;
    Ok(MemoryEvidenceLink {
        derived_fact_id: parse_uuid(
            &row.try_get::<String, _>("derived_fact_id")?,
            "memory_evidence_links.derived_fact_id",
        )?,
        source_fact_id: parse_uuid(
            &row.try_get::<String, _>("source_fact_id")?,
            "memory_evidence_links.source_fact_id",
        )?,
        scope_key: row.try_get("scope_key")?,
        relation,
        created_at: parse_dt(
            &row.try_get::<String, _>("created_at")?,
            "memory_evidence_links.created_at",
        )?,
    })
}

pub(crate) fn decode_transition_row(
    row: &SqliteRow,
) -> Result<MemoryTransitionRecord, StorageError> {
    let kind_raw: String = row.try_get("transition_kind")?;
    let transition_kind =
        MemoryTransitionKind::parse(&kind_raw).ok_or_else(|| StorageError::CorruptData {
            field: "memory_transitions.transition_kind",
            details: kind_raw,
        })?;
    Ok(MemoryTransitionRecord {
        id: parse_uuid(&row.try_get::<String, _>("id")?, "memory_transitions.id")?,
        scope_key: row.try_get("scope_key")?,
        from_fact_id: parse_opt_id::<Uuid>(
            row.try_get("from_fact_id")?,
            "memory_transitions.from_fact_id",
        )?,
        to_fact_id: parse_opt_id::<Uuid>(
            row.try_get("to_fact_id")?,
            "memory_transitions.to_fact_id",
        )?,
        transition_kind,
        effective_at: parse_dt(
            &row.try_get::<String, _>("effective_at")?,
            "memory_transitions.effective_at",
        )?,
        recorded_at: parse_dt(
            &row.try_get::<String, _>("recorded_at")?,
            "memory_transitions.recorded_at",
        )?,
        actor: row.try_get("actor")?,
        reason: row.try_get("reason")?,
        evidence_message_id: parse_opt_id::<MessageId>(
            row.try_get("evidence_message_id")?,
            "memory_transitions.evidence_message_id",
        )?,
        conflict_id: parse_opt_id::<Uuid>(
            row.try_get("conflict_id")?,
            "memory_transitions.conflict_id",
        )?,
        metadata_json: row.try_get("metadata_json")?,
    })
}

pub(crate) fn decode_conflict_row(row: &SqliteRow) -> Result<MemoryConflictRecord, StorageError> {
    let kind_raw: String = row.try_get("conflict_kind")?;
    let conflict_kind =
        ConflictKind::parse(&kind_raw).ok_or_else(|| StorageError::CorruptData {
            field: "memory_conflicts.conflict_kind",
            details: kind_raw,
        })?;
    let status_raw: String = row.try_get("status")?;
    let status = ConflictStatus::parse(&status_raw).ok_or_else(|| StorageError::CorruptData {
        field: "memory_conflicts.status",
        details: status_raw,
    })?;
    Ok(MemoryConflictRecord {
        id: parse_uuid(&row.try_get::<String, _>("id")?, "memory_conflicts.id")?,
        scope_key: row.try_get("scope_key")?,
        fact_a_id: parse_uuid(
            &row.try_get::<String, _>("fact_a_id")?,
            "memory_conflicts.fact_a_id",
        )?,
        fact_b_id: parse_uuid(
            &row.try_get::<String, _>("fact_b_id")?,
            "memory_conflicts.fact_b_id",
        )?,
        conflict_kind,
        status,
        similarity_score: row
            .try_get::<Option<f64>, _>("similarity_score")?
            .map(|v| v as f32),
        detector: row.try_get("detector")?,
        reason: row.try_get("reason")?,
        winning_fact_id: parse_opt_id::<Uuid>(
            row.try_get("winning_fact_id")?,
            "memory_conflicts.winning_fact_id",
        )?,
        resolution_note: row.try_get("resolution_note")?,
        detected_at: parse_dt(
            &row.try_get::<String, _>("detected_at")?,
            "memory_conflicts.detected_at",
        )?,
        resolved_at: parse_opt_dt(row.try_get("resolved_at")?, "memory_conflicts.resolved_at")?,
        updated_at: parse_dt(
            &row.try_get::<String, _>("updated_at")?,
            "memory_conflicts.updated_at",
        )?,
    })
}
