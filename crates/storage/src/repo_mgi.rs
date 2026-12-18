//! SQLite repository managing MGI provenance, evidence links, temporal transitions, and conflicts.

use std::collections::{HashMap, HashSet, VecDeque};

use chrono::{DateTime, Utc};
use companion_core::{MemoryEvidenceLink, MemoryProvenanceRecord, MemoryTransitionRecord};
use sqlx::SqliteConnection;
use uuid::Uuid;

use crate::error::StorageError;
use crate::pool::Database;
use crate::repo_mgi_codec::{
    decode_evidence_link_row, decode_provenance_row, decode_transition_row,
};

/// Transactional SQLite repository for MGI epistemic & temporal sidecar tables.
#[derive(Debug, Clone)]
pub struct MemoryIntegrityRepository {
    db: Database,
}

impl MemoryIntegrityRepository {
    /// Creates a repository backed by `db`.
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    /// Returns a clone of the underlying database handle.
    #[must_use]
    pub fn database(&self) -> &Database {
        &self.db
    }

    /// Inserts or updates a normalized [`MemoryProvenanceRecord`] for `scope_key`.
    pub async fn upsert_provenance(
        &self,
        scope_key: &str,
        rec: &MemoryProvenanceRecord,
    ) -> Result<(), StorageError> {
        let mut tx = self.db.pool().begin().await?;
        Self::upsert_provenance_in_tx(&mut tx, scope_key, rec).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Inserts or updates a normalized [`MemoryProvenanceRecord`] inside an active transaction.
    pub async fn upsert_provenance_in_tx(
        conn: &mut SqliteConnection,
        scope_key: &str,
        rec: &MemoryProvenanceRecord,
    ) -> Result<(), StorageError> {
        let mut norm = rec.clone();
        norm.validate_and_normalize();
        let evidence_json = serde_json::to_string(&norm.supporting_evidence_ids).map_err(|e| {
            StorageError::CorruptData {
                field: "memory_fact_provenance.supporting_evidence_ids_json",
                details: e.to_string(),
            }
        })?;
        let now_str = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO memory_fact_provenance (
                fact_id, scope_key, schema_version, epistemic_status, authority_tier,
                confidence, base_confidence, confidence_source, source_conversation_id,
                source_message_id, source_persona_id, source_timestamp, source_quote_or_ref,
                extracted_at, extraction_method, supporting_evidence_ids_json, legacy_unverified,
                temporal_validity_kind, summarized_at, last_decayed_at, invalidation_reason, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
            ON CONFLICT(fact_id) DO UPDATE SET
                scope_key = excluded.scope_key,
                schema_version = excluded.schema_version,
                epistemic_status = excluded.epistemic_status,
                authority_tier = excluded.authority_tier,
                confidence = excluded.confidence,
                base_confidence = excluded.base_confidence,
                confidence_source = excluded.confidence_source,
                source_conversation_id = excluded.source_conversation_id,
                source_message_id = excluded.source_message_id,
                source_persona_id = excluded.source_persona_id,
                source_timestamp = excluded.source_timestamp,
                source_quote_or_ref = excluded.source_quote_or_ref,
                extracted_at = excluded.extracted_at,
                extraction_method = excluded.extraction_method,
                supporting_evidence_ids_json = excluded.supporting_evidence_ids_json,
                legacy_unverified = excluded.legacy_unverified,
                temporal_validity_kind = excluded.temporal_validity_kind,
                summarized_at = COALESCE(excluded.summarized_at, memory_fact_provenance.summarized_at),
                last_decayed_at = COALESCE(excluded.last_decayed_at, memory_fact_provenance.last_decayed_at),
                invalidation_reason = COALESCE(excluded.invalidation_reason, memory_fact_provenance.invalidation_reason),
                updated_at = excluded.updated_at",
        )
        .bind(norm.fact_id.to_string())
        .bind(scope_key)
        .bind(i64::from(norm.schema_version))
        .bind(norm.epistemic_status.as_str())
        .bind(norm.authority_tier.as_i64())
        .bind(norm.confidence.map(f64::from))
        .bind(f64::from(norm.base_confidence))
        .bind(norm.confidence_source.as_str())
        .bind(norm.source_conversation_id.map(|id| id.to_string()))
        .bind(norm.source_message_id.map(|id| id.to_string()))
        .bind(norm.source_persona_id.map(|id| id.to_string()))
        .bind(norm.source_timestamp.map(|dt| dt.to_rfc3339()))
        .bind(norm.source_quote_or_ref)
        .bind(norm.extracted_at.to_rfc3339())
        .bind(norm.extraction_method.as_str())
        .bind(evidence_json)
        .bind(i64::from(norm.legacy_unverified))
        .bind(norm.temporal_validity_kind.as_str())
        .bind(norm.summarized_at.map(|dt| dt.to_rfc3339()))
        .bind(norm.last_decayed_at.map(|dt| dt.to_rfc3339()))
        .bind(norm.invalidation_reason)
        .bind(now_str)
        .execute(conn)
        .await?;
        Ok(())
    }

    /// Loads provenance for `fact_id` strictly within `scope_key`.
    pub async fn get_provenance(
        &self,
        scope_key: &str,
        fact_id: Uuid,
    ) -> Result<Option<MemoryProvenanceRecord>, StorageError> {
        let row = sqlx::query(
            "SELECT * FROM memory_fact_provenance WHERE fact_id = ?1 AND scope_key = ?2",
        )
        .bind(fact_id.to_string())
        .bind(scope_key)
        .fetch_optional(self.db.pool())
        .await?;
        row.as_ref().map(decode_provenance_row).transpose()
    }

    /// Batch-loads provenance records for `fact_ids` strictly within `scope_key`.
    pub async fn get_provenance_batch(
        &self,
        scope_key: &str,
        fact_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, MemoryProvenanceRecord>, StorageError> {
        if fact_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut out = HashMap::with_capacity(fact_ids.len());
        for chunk in fact_ids.chunks(200) {
            let placeholders: String = (0..chunk.len())
                .map(|i| format!("?{}", i + 2))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT * FROM memory_fact_provenance WHERE scope_key = ?1 AND fact_id IN ({placeholders})"
            );
            let mut q = sqlx::query(&sql).bind(scope_key);
            for id in chunk {
                q = q.bind(id.to_string());
            }
            for row in q.fetch_all(self.db.pool()).await? {
                let rec = decode_provenance_row(&row)?;
                out.insert(rec.fact_id, rec);
            }
        }
        Ok(out)
    }

    /// Marks source facts as summarized without mutating `facts.metadata`.
    pub async fn mark_summarized_in_tx(
        conn: &mut SqliteConnection,
        scope_key: &str,
        fact_ids: &[Uuid],
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        let ts = now.to_rfc3339();
        for id in fact_ids {
            sqlx::query(
                "UPDATE memory_fact_provenance SET summarized_at = ?1, updated_at = ?1 WHERE fact_id = ?2 AND scope_key = ?3",
            )
            .bind(&ts)
            .bind(id.to_string())
            .bind(scope_key)
            .execute(&mut *conn)
            .await?;
        }
        Ok(())
    }

    /// Records an invalidation audit reason on `fact_id` within `scope_key`.
    pub async fn mark_invalidation_reason_in_tx(
        conn: &mut SqliteConnection,
        scope_key: &str,
        fact_id: Uuid,
        reason: &str,
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        sqlx::query(
            "UPDATE memory_fact_provenance SET invalidation_reason = ?1, updated_at = ?2 WHERE fact_id = ?3 AND scope_key = ?4",
        )
        .bind(reason)
        .bind(now.to_rfc3339())
        .bind(fact_id.to_string())
        .bind(scope_key)
        .execute(conn)
        .await?;
        Ok(())
    }

    /// Updates non-compounding confidence decay state in `memory_fact_provenance`.
    pub async fn update_decay_in_tx(
        conn: &mut SqliteConnection,
        scope_key: &str,
        fact_id: Uuid,
        new_conf: f32,
        now: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        let ts = now.to_rfc3339();
        sqlx::query(
            "UPDATE memory_fact_provenance SET confidence = ?1, last_decayed_at = ?2, updated_at = ?2 WHERE fact_id = ?3 AND scope_key = ?4",
        )
        .bind(f64::from(new_conf))
        .bind(&ts)
        .bind(fact_id.to_string())
        .bind(scope_key)
        .execute(conn)
        .await?;
        Ok(())
    }

    /// Persists N:1 evidence lineage links idempotently.
    pub async fn record_evidence_links_in_tx(
        conn: &mut SqliteConnection,
        links: &[MemoryEvidenceLink],
    ) -> Result<(), StorageError> {
        for link in links {
            sqlx::query(
                "INSERT OR IGNORE INTO memory_evidence_links (derived_fact_id, source_fact_id, scope_key, relation, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .bind(link.derived_fact_id.to_string())
            .bind(link.source_fact_id.to_string())
            .bind(&link.scope_key)
            .bind(link.relation.as_str())
            .bind(link.created_at.to_rfc3339())
            .execute(&mut *conn)
            .await?;
        }
        Ok(())
    }

    /// Lists source links backing `derived_fact_id` strictly within `scope_key`.
    pub async fn list_evidence_links_for_derived(
        &self,
        scope_key: &str,
        derived_fact_id: Uuid,
    ) -> Result<Vec<MemoryEvidenceLink>, StorageError> {
        let rows = sqlx::query(
            "SELECT * FROM memory_evidence_links WHERE derived_fact_id = ?1 AND scope_key = ?2 ORDER BY created_at ASC",
        )
        .bind(derived_fact_id.to_string())
        .bind(scope_key)
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_evidence_link_row).collect()
    }

    /// Lists derived links referencing `source_fact_id` strictly within `scope_key`.
    pub async fn list_derived_for_source(
        &self,
        scope_key: &str,
        source_fact_id: Uuid,
    ) -> Result<Vec<MemoryEvidenceLink>, StorageError> {
        let rows = sqlx::query(
            "SELECT * FROM memory_evidence_links WHERE source_fact_id = ?1 AND scope_key = ?2 ORDER BY created_at ASC",
        )
        .bind(source_fact_id.to_string())
        .bind(scope_key)
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_evidence_link_row).collect()
    }

    /// Records a temporal transition in `memory_transitions`.
    pub async fn record_transition_in_tx(
        conn: &mut SqliteConnection,
        rec: &MemoryTransitionRecord,
    ) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO memory_transitions (
                id, scope_key, from_fact_id, to_fact_id, transition_kind,
                effective_at, recorded_at, actor, reason, evidence_message_id, conflict_id, metadata_json
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        )
        .bind(rec.id.to_string())
        .bind(&rec.scope_key)
        .bind(rec.from_fact_id.map(|id| id.to_string()))
        .bind(rec.to_fact_id.map(|id| id.to_string()))
        .bind(rec.transition_kind.as_str())
        .bind(rec.effective_at.to_rfc3339())
        .bind(rec.recorded_at.to_rfc3339())
        .bind(&rec.actor)
        .bind(&rec.reason)
        .bind(rec.evidence_message_id.map(|id| id.to_string()))
        .bind(rec.conflict_id.map(|id| id.to_string()))
        .bind(&rec.metadata_json)
        .execute(conn)
        .await?;
        Ok(())
    }

    /// Lists transitions touching `fact_id` strictly within `scope_key`.
    pub async fn list_transitions_for_fact(
        &self,
        scope_key: &str,
        fact_id: Uuid,
    ) -> Result<Vec<MemoryTransitionRecord>, StorageError> {
        let id_str = fact_id.to_string();
        let rows = sqlx::query(
            "SELECT * FROM memory_transitions
             WHERE scope_key = ?1 AND (from_fact_id = ?2 OR to_fact_id = ?2)
             ORDER BY effective_at ASC, recorded_at ASC",
        )
        .bind(scope_key)
        .bind(&id_str)
        .fetch_all(self.db.pool())
        .await?;
        rows.iter().map(decode_transition_row).collect()
    }

    /// Walks the connected supersession graph around `fact_id` safely within `scope_key`.
    pub async fn walk_supersession_chain(
        &self,
        scope_key: &str,
        fact_id: Uuid,
        max_hops: usize,
    ) -> Result<Vec<MemoryTransitionRecord>, StorageError> {
        let mut visited_facts = HashSet::from([fact_id]);
        let mut seen_transitions = HashSet::new();
        let mut queue = VecDeque::from([(fact_id, 0usize)]);
        let mut out = Vec::new();

        while let Some((cur, depth)) = queue.pop_front() {
            if depth >= max_hops {
                continue;
            }
            for tr in self.list_transitions_for_fact(scope_key, cur).await? {
                if seen_transitions.insert(tr.id) {
                    if let Some(from_id) = tr.from_fact_id
                        && visited_facts.insert(from_id)
                    {
                        queue.push_back((from_id, depth + 1));
                    }
                    if let Some(to_id) = tr.to_fact_id
                        && visited_facts.insert(to_id)
                    {
                        queue.push_back((to_id, depth + 1));
                    }
                    out.push(tr);
                }
            }
        }
        out.sort_by_key(|t| (t.effective_at, t.recorded_at));
        Ok(out)
    }

    /// Deletes all MGI sidecar records belonging to `scope_key` inside an active transaction.
    pub async fn delete_scope_in_tx(
        conn: &mut SqliteConnection,
        scope_key: &str,
    ) -> Result<u64, StorageError> {
        let mut removed = 0u64;
        for table in [
            "memory_conflicts",
            "memory_transitions",
            "memory_evidence_links",
            "memory_fact_provenance",
        ] {
            let sql = format!("DELETE FROM {table} WHERE scope_key = ?1");
            removed += sqlx::query(&sql)
                .bind(scope_key)
                .execute(&mut *conn)
                .await?
                .rows_affected();
        }
        Ok(removed)
    }
}
