//! Legacy Engram provenance backfill and conflict persistence for [`MemoryIntegrityRepository`].

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use companion_core::{
    AuthorityTier, ConfidenceSource, ConflictStatus, EPISTEMIC_METADATA_KEY,
    EPISTEMIC_SCHEMA_VERSION, EpistemicStatus, ExtractionMethod, MemoryConflictRecord,
    MemoryProvenanceRecord, PersonaId, TemporalValidityKind,
};
use sqlx::{Row, SqliteConnection};
use uuid::Uuid;

use crate::error::StorageError;
use crate::repo_mgi::MemoryIntegrityRepository;
use crate::repo_mgi_codec::{canonical_pair, decode_conflict_row, parse_dt};

impl MemoryIntegrityRepository {
    /// Records a canonicalized conflict pair (`fact_a_id < fact_b_id`), returning any existing open ID.
    pub async fn record_conflict_in_tx(
        conn: &mut SqliteConnection,
        rec: &MemoryConflictRecord,
    ) -> Result<Uuid, StorageError> {
        let (a, b) = canonical_pair(rec.fact_a_id, rec.fact_b_id);
        let a_str = a.to_string();
        let b_str = b.to_string();
        if let Some(existing) = sqlx::query_scalar::<_, String>(
            "SELECT id FROM memory_conflicts WHERE scope_key = ?1 AND fact_a_id = ?2 AND fact_b_id = ?3 AND status = 'open'",
        )
        .bind(&rec.scope_key)
        .bind(&a_str)
        .bind(&b_str)
        .fetch_optional(&mut *conn)
        .await?
        {
            return Uuid::parse_str(&existing).map_err(|e| StorageError::CorruptData {
                field: "memory_conflicts.id",
                details: e.to_string(),
            });
        }
        sqlx::query(
            "INSERT INTO memory_conflicts (
                id, scope_key, fact_a_id, fact_b_id, conflict_kind, status, similarity_score,
                detector, reason, winning_fact_id, resolution_note, detected_at, resolved_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        )
        .bind(rec.id.to_string())
        .bind(&rec.scope_key)
        .bind(&a_str)
        .bind(&b_str)
        .bind(rec.conflict_kind.as_str())
        .bind(rec.status.as_str())
        .bind(rec.similarity_score.map(f64::from))
        .bind(&rec.detector)
        .bind(&rec.reason)
        .bind(rec.winning_fact_id.map(|id| id.to_string()))
        .bind(rec.resolution_note.as_deref())
        .bind(rec.detected_at.to_rfc3339())
        .bind(rec.resolved_at.map(|dt| dt.to_rfc3339()))
        .bind(rec.updated_at.to_rfc3339())
        .execute(conn)
        .await?;
        Ok(rec.id)
    }

    /// Lists unresolved conflicts strictly within `scope_key`.
    pub async fn list_open_conflicts(
        &self,
        scope_key: &str,
    ) -> Result<Vec<MemoryConflictRecord>, StorageError> {
        let rows = sqlx::query(
            "SELECT * FROM memory_conflicts WHERE scope_key = ?1 AND status = 'open' ORDER BY detected_at DESC",
        )
        .bind(scope_key)
        .fetch_all(self.database().pool())
        .await?;
        rows.iter().map(decode_conflict_row).collect()
    }

    /// Resolves a specific conflict inside `scope_key`.
    pub async fn resolve_conflict_in_tx(
        conn: &mut SqliteConnection,
        scope_key: &str,
        conflict_id: Uuid,
        status: ConflictStatus,
        winning_fact_id: Option<Uuid>,
        note: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        let ts = now.to_rfc3339();
        sqlx::query(
            "UPDATE memory_conflicts
             SET status = ?1, winning_fact_id = ?2, resolution_note = ?3, resolved_at = ?4, updated_at = ?4
             WHERE id = ?5 AND scope_key = ?6",
        )
        .bind(status.as_str())
        .bind(winning_fact_id.map(|id| id.to_string()))
        .bind(note)
        .bind(&ts)
        .bind(conflict_id.to_string())
        .bind(scope_key)
        .execute(conn)
        .await?;
        Ok(())
    }

    /// Dismisses any open conflicts involving `fact_id` within `scope_key`.
    pub async fn dismiss_conflicts_for_fact_in_tx(
        conn: &mut SqliteConnection,
        scope_key: &str,
        fact_id: Uuid,
        note: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        let ts = now.to_rfc3339();
        let fid = fact_id.to_string();
        sqlx::query(
            "UPDATE memory_conflicts
             SET status = 'dismissed', resolution_note = ?1, resolved_at = ?2, updated_at = ?2
             WHERE scope_key = ?3 AND status = 'open' AND (fact_a_id = ?4 OR fact_b_id = ?4)",
        )
        .bind(note)
        .bind(&ts)
        .bind(scope_key)
        .bind(&fid)
        .execute(conn)
        .await?;
        Ok(())
    }

    /// Idempotently backfills provenance for Engram `facts` missing from `memory_fact_provenance`.
    pub async fn backfill_legacy_facts_from_engram(&self) -> Result<u64, StorageError> {
        let mut tx = self.database().pool().begin().await?;
        let has_facts: Option<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'facts'",
        )
        .fetch_optional(&mut *tx)
        .await?;
        if has_facts.is_none() {
            tx.commit().await?;
            return Ok(0);
        }

        let lib_rows = sqlx::query(
            "SELECT id, rel_path, content_hash, updated_at FROM library_files WHERE status = 'ingested' AND content_hash IS NOT NULL",
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut library_index: HashMap<String, (String, String, String)> =
            HashMap::with_capacity(lib_rows.len());
        for row in lib_rows {
            let rel: String = row.try_get("rel_path")?;
            let fid: String = row.try_get("id")?;
            let hash: String = row.try_get("content_hash")?;
            let upd: String = row.try_get("updated_at")?;
            library_index.insert(rel, (fid, hash, upd));
        }

        let missing = sqlx::query(
            "SELECT f.id, f.org_id, f.user_id, f.source, f.confidence, f.created_at, f.invalid_at, f.superseded_by, f.metadata
             FROM facts f
             LEFT JOIN memory_fact_provenance p ON p.fact_id = f.id
             WHERE p.fact_id IS NULL",
        )
        .fetch_all(&mut *tx)
        .await?;

        let mut count = 0u64;
        for row in missing {
            let id_str: String = row.try_get("id")?;
            let Ok(fact_id) = Uuid::parse_str(id_str.trim()) else {
                continue;
            };
            let org_id: String = row.try_get("org_id")?;
            let user_id: Option<String> = row.try_get("user_id")?;
            let scope_key = match user_id.as_deref() {
                Some(u) if !u.is_empty() => format!("{org_id}:{u}"),
                _ => format!("{org_id}:"),
            };
            let source: Option<String> = row.try_get("source")?;
            let confidence = row
                .try_get::<Option<f64>, _>("confidence")?
                .map(|c| c as f32);
            let created_at = parse_dt(&row.try_get::<String, _>("created_at")?, "facts.created_at")
                .unwrap_or_else(|_| Utc::now());
            let invalid_at: Option<String> = row.try_get("invalid_at")?;
            let superseded_by: Option<String> = row.try_get("superseded_by")?;
            let meta_raw: String = row.try_get("metadata")?;

            let mut rec = recover_or_legacy_record(
                fact_id,
                user_id.as_deref(),
                source,
                confidence,
                created_at,
                &meta_raw,
                &library_index,
            );
            if rec.invalidation_reason.is_none() {
                if superseded_by.is_some() {
                    rec.invalidation_reason = Some("superseded".to_owned());
                } else if invalid_at.is_some() {
                    rec.invalidation_reason = Some("invalidated".to_owned());
                }
            }
            Self::upsert_provenance_in_tx(&mut tx, &scope_key, &rec).await?;
            count += 1;
        }
        tx.commit().await?;
        Ok(count)
    }
}

fn recover_or_legacy_record(
    fact_id: Uuid,
    user_id: Option<&str>,
    source: Option<String>,
    confidence: Option<f32>,
    created_at: DateTime<Utc>,
    meta_raw: &str,
    library_index: &HashMap<String, (String, String, String)>,
) -> MemoryProvenanceRecord {
    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(meta_raw)
        && let Some(raw_ep) = map.get(EPISTEMIC_METADATA_KEY)
        && let Ok(mut rec) = serde_json::from_value::<MemoryProvenanceRecord>(raw_ep.clone())
    {
        rec.fact_id = fact_id;
        rec.validate_and_normalize();
        return rec;
    }

    if user_id == Some("library")
        && let Some(src) = source.as_deref()
        && let Some(rest) = src.strip_prefix("library:")
        && let Some((rel_path, chunk_suffix)) = rest.rsplit_once("#chunk:")
        && let Some((file_id, hash, updated_at)) = library_index.get(rel_path)
    {
        let hash_prefix: String = hash.chars().take(12).collect();
        let mut rec = MemoryProvenanceRecord {
            schema_version: EPISTEMIC_SCHEMA_VERSION,
            fact_id,
            epistemic_status: EpistemicStatus::Verified,
            authority_tier: AuthorityTier::VerifiedEvidence,
            confidence: Some(0.95),
            base_confidence: 0.95,
            confidence_source: ConfidenceSource::DocumentDirect,
            source_conversation_id: None,
            source_message_id: None,
            source_persona_id: None,
            source_timestamp: parse_dt(updated_at, "library_files.updated_at").ok(),
            source_quote_or_ref: Some(src.to_owned()),
            extracted_at: created_at,
            extraction_method: ExtractionMethod::LibraryDocumentIngest,
            supporting_evidence_ids: vec![format!(
                "library:{file_id}#chunk:{chunk_suffix}@sha256:{hash_prefix}"
            )],
            legacy_unverified: false,
            temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
            summarized_at: None,
            last_decayed_at: None,
            invalidation_reason: None,
        };
        rec.validate_and_normalize();
        return rec;
    }

    let persona_id = user_id.and_then(|u| u.parse::<PersonaId>().ok());
    if matches!(
        source.as_deref(),
        Some("consolidation:summarize" | "consolidation:reflect")
    ) {
        let method = if source.as_deref() == Some("consolidation:reflect") {
            ExtractionMethod::ConsolidationReflect
        } else {
            ExtractionMethod::ConsolidationSummarize
        };
        let mut rec = MemoryProvenanceRecord {
            schema_version: EPISTEMIC_SCHEMA_VERSION,
            fact_id,
            epistemic_status: EpistemicStatus::Inferred,
            authority_tier: AuthorityTier::LegacyUnverified,
            confidence: confidence.map(|c| c.min(0.50)),
            base_confidence: confidence
                .filter(|c| c.is_finite())
                .map_or(0.50, |c| c.clamp(0.0, 0.50)),
            confidence_source: ConfidenceSource::LegacyUnrated,
            source_conversation_id: None,
            source_message_id: None,
            source_persona_id: persona_id,
            source_timestamp: None,
            source_quote_or_ref: source,
            extracted_at: created_at,
            extraction_method: method,
            supporting_evidence_ids: Vec::new(),
            legacy_unverified: true,
            temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
            summarized_at: None,
            last_decayed_at: None,
            invalidation_reason: None,
        };
        rec.validate_and_normalize();
        return rec;
    }

    MemoryProvenanceRecord::legacy_unverified(fact_id, persona_id, source, confidence, created_at)
}
