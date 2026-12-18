//! Companion MGI extensions for [`EngramMemoryService`].

use chrono::{DateTime, Utc};
use companion_core::{
    AuthorityTier, ConfidenceSource, ConflictStatus, EPISTEMIC_SCHEMA_VERSION, EpistemicStatus,
    ExtractionMethod, MemoryConflictRecord, MemoryProvenanceRecord, MemoryTransitionKind,
    MemoryTransitionRecord, PersonaId, TemporalValidityKind,
};
use companion_engine::DreadnoughtClient;
use companion_storage::MemoryIntegrityRepository;
use engram::{Fact, FactId, MemoryTier, Scope};
use sqlx::Row;
use uuid::Uuid;

use crate::epistemic::{ExtractionTurnContext, provenance_for_source};
use crate::error::MemoryServiceError;
use crate::extraction::{
    extract_turn_facts_with_context as run_extraction,
    extract_turn_facts_with_context_cancellable as run_extraction_cancellable, gather_candidates,
};
use crate::service::{EngramMemoryService, library_scope, persona_scope, scope_key};
use crate::temporal_queries::{
    get_supersession_chain_scoped, list_fact_history_scoped, recall_as_of_scoped,
};
use crate::temporal_store::{commit_fact_atomically, store_facts_batch_in_scope};
use crate::vector_store::scope_partition_key;

impl EngramMemoryService {
    /// Stores a fact with explicit MGI provenance, running atomic temporal reconciliation.
    pub async fn store_fact_with_provenance(
        &self,
        persona_id: PersonaId,
        text: &str,
        tier: MemoryTier,
        category: Option<&str>,
        source: Option<&str>,
        provenance: MemoryProvenanceRecord,
    ) -> Result<FactId, MemoryServiceError> {
        self.store_scoped_fact_atomic(
            persona_scope(persona_id),
            text,
            tier,
            category,
            source,
            provenance,
        )
        .await
    }

    /// Batch-embeds and atomically commits `(text, tier, category, source, provenance)` items.
    #[allow(clippy::type_complexity)]
    pub async fn store_facts_batch_with_provenance(
        &self,
        persona_id: PersonaId,
        items: Vec<(
            String,
            MemoryTier,
            Option<String>,
            Option<String>,
            MemoryProvenanceRecord,
        )>,
    ) -> Result<Vec<FactId>, MemoryServiceError> {
        let scope = persona_scope(persona_id);
        store_facts_batch_in_scope(
            self.db.pool(),
            &self.vector_store,
            self.embedder.as_ref(),
            &self.mgi_repo,
            &scope,
            items,
        )
        .await
    }

    /// Stores a `~/library` chunk with verified document provenance referencing `rel_path`.
    pub async fn store_library_chunk_with_provenance(
        &self,
        text: &str,
        provenance_label: &str,
        rel_path: &str,
    ) -> Result<FactId, MemoryServiceError> {
        let now = Utc::now();
        let prov = MemoryProvenanceRecord {
            schema_version: EPISTEMIC_SCHEMA_VERSION,
            fact_id: Uuid::nil(),
            epistemic_status: EpistemicStatus::Verified,
            authority_tier: AuthorityTier::VerifiedEvidence,
            confidence: Some(0.95),
            base_confidence: 0.95,
            confidence_source: ConfidenceSource::DocumentDirect,
            source_conversation_id: None,
            source_message_id: None,
            source_persona_id: None,
            source_timestamp: Some(now),
            source_quote_or_ref: Some(provenance_label.to_owned()),
            extracted_at: now,
            extraction_method: ExtractionMethod::LibraryDocumentIngest,
            supporting_evidence_ids: vec![
                provenance_label.to_owned(),
                format!("library_rel:{rel_path}"),
            ],
            legacy_unverified: false,
            temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
            summarized_at: None,
            last_decayed_at: None,
            invalidation_reason: None,
        };
        self.store_scoped_fact_atomic(
            library_scope(),
            text,
            MemoryTier::Knowledge,
            Some("library"),
            Some(provenance_label),
            prov,
        )
        .await
    }

    /// Extracts turn facts using originating message/conversation/persona grounding context.
    pub async fn extract_turn_facts_with_context(
        &self,
        user_text: &str,
        assistant_text: &str,
        client: &DreadnoughtClient,
        ctx: ExtractionTurnContext,
    ) -> Result<Vec<FactId>, MemoryServiceError> {
        let scope = persona_scope(ctx.persona_id);
        run_extraction(
            self.db.pool(),
            &self.vector_store,
            self.embedder.as_ref(),
            &self.mgi_repo,
            &scope,
            user_text,
            assistant_text,
            client,
            ctx,
        )
        .await
    }

    /// Extracts turn facts with cancellation scoped to the remote LLM call so local commits finish.
    pub async fn extract_turn_facts_with_context_cancellable(
        &self,
        user_text: &str,
        assistant_text: &str,
        client: &DreadnoughtClient,
        ctx: ExtractionTurnContext,
        llm_cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<(Vec<FactId>, bool), MemoryServiceError> {
        let scope = persona_scope(ctx.persona_id);
        run_extraction_cancellable(
            self.db.pool(),
            &self.vector_store,
            self.embedder.as_ref(),
            &self.mgi_repo,
            &scope,
            user_text,
            assistant_text,
            client,
            ctx,
            Some(llm_cancel),
        )
        .await
    }

    /// Recalls facts valid within `persona_id` at point-in-time `as_of` (includes historical).
    pub async fn recall_as_of(
        &self,
        persona_id: PersonaId,
        query: &str,
        as_of: DateTime<Utc>,
        max_results: usize,
    ) -> Result<Vec<Fact>, MemoryServiceError> {
        recall_as_of_scoped(
            self.db.pool(),
            &persona_scope(persona_id),
            query,
            as_of,
            max_results,
        )
        .await
    }

    /// Lists chronological fact history within `persona_id`, optionally filtered by `query`.
    pub async fn list_fact_history(
        &self,
        persona_id: PersonaId,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Fact>, MemoryServiceError> {
        list_fact_history_scoped(self.db.pool(), &persona_scope(persona_id), query, limit).await
    }

    /// Returns the chronologically ordered supersession chain containing `fact_id`.
    pub async fn get_supersession_chain(
        &self,
        persona_id: PersonaId,
        fact_id: FactId,
    ) -> Result<Vec<Fact>, MemoryServiceError> {
        get_supersession_chain_scoped(
            self.db.pool(),
            &self.mgi_repo,
            &persona_scope(persona_id),
            fact_id,
        )
        .await
    }

    /// Lists unresolved memory conflicts within `persona_id`.
    pub async fn list_open_conflicts(
        &self,
        persona_id: PersonaId,
    ) -> Result<Vec<MemoryConflictRecord>, MemoryServiceError> {
        Ok(self
            .mgi_repo
            .list_open_conflicts(&scope_key(persona_id))
            .await?)
    }

    /// Resolves a memory conflict inside `persona_id` and invalidates the losing side if chosen.
    pub async fn resolve_conflict(
        &self,
        persona_id: PersonaId,
        conflict_id: Uuid,
        resolution: ConflictStatus,
        winning_fact_id: Option<FactId>,
        note: Option<&str>,
    ) -> Result<(), MemoryServiceError> {
        let sk = scope_key(persona_id);
        let scope = persona_scope(persona_id);
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let _gate = self.vector_store.write_gate().lock().await;
        let mut tx = self
            .db
            .pool()
            .begin()
            .await
            .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

        let row = sqlx::query(
            "SELECT fact_a_id, fact_b_id FROM memory_conflicts WHERE id = ?1 AND scope_key = ?2",
        )
        .bind(conflict_id.to_string())
        .bind(&sk)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

        let (resolved_status, resolved_win, loser_ids): (
            ConflictStatus,
            Option<FactId>,
            Vec<FactId>,
        ) = if let Some(r) = row {
            let a = r
                .try_get::<String, _>("fact_a_id")
                .ok()
                .and_then(|s| s.parse::<Uuid>().ok());
            let b = r
                .try_get::<String, _>("fact_b_id")
                .ok()
                .and_then(|s| s.parse::<Uuid>().ok());
            match (winning_fact_id, resolution, a, b) {
                (Some(win), _, Some(aid), Some(bid)) if win == aid => {
                    (ConflictStatus::ResolvedKeepA, Some(aid), vec![bid])
                }
                (Some(win), _, Some(aid), Some(bid)) if win == bid => {
                    (ConflictStatus::ResolvedKeepB, Some(bid), vec![aid])
                }
                (None, ConflictStatus::ResolvedKeepA, Some(aid), Some(bid)) => {
                    (ConflictStatus::ResolvedKeepA, Some(aid), vec![bid])
                }
                (None, ConflictStatus::ResolvedKeepB, Some(aid), Some(bid)) => {
                    (ConflictStatus::ResolvedKeepB, Some(bid), vec![aid])
                }
                (_, ConflictStatus::ResolvedBothInvalid, aid, bid) => (
                    ConflictStatus::ResolvedBothInvalid,
                    None,
                    aid.into_iter().chain(bid).collect(),
                ),
                (win, other, _, _) => (other, win, Vec::new()),
            }
        } else {
            (resolution, winning_fact_id, Vec::new())
        };

        MemoryIntegrityRepository::resolve_conflict_in_tx(
            &mut tx,
            &sk,
            conflict_id,
            resolved_status,
            resolved_win,
            note,
            now,
        )
        .await?;

        for lose_id in &loser_ids {
            sqlx::query(
                "UPDATE facts SET invalid_at = ?1, superseded_by = ?2
                 WHERE id = ?3 AND org_id = ?4 AND user_id IS ?5 AND invalid_at IS NULL",
            )
            .bind(&now_str)
            .bind(resolved_win.map(|id| id.to_string()))
            .bind(lose_id.to_string())
            .bind(&scope.org_id)
            .bind(scope.user_id.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

            sqlx::query(
                "UPDATE engram_vectors SET is_historical = 1, updated_at = ?1 WHERE fact_id = ?2",
            )
            .bind(&now_str)
            .bind(lose_id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

            MemoryIntegrityRepository::mark_invalidation_reason_in_tx(
                &mut tx,
                &sk,
                *lose_id,
                "conflict_resolved",
                now,
            )
            .await?;

            MemoryIntegrityRepository::record_transition_in_tx(
                &mut tx,
                &MemoryTransitionRecord {
                    id: Uuid::new_v4(),
                    scope_key: sk.clone(),
                    from_fact_id: Some(*lose_id),
                    to_fact_id: resolved_win,
                    transition_kind: MemoryTransitionKind::ContradictResolve,
                    effective_at: now,
                    recorded_at: now,
                    actor: "conflict_resolver".to_owned(),
                    reason: note.unwrap_or("conflict resolved").to_owned(),
                    evidence_message_id: None,
                    conflict_id: Some(conflict_id),
                    metadata_json: "{}".to_owned(),
                },
            )
            .await?;
        }

        tx.commit()
            .await
            .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

        for lose_id in loser_ids {
            let _ = self.vector_store.move_to_historical_in_memory(&sk, lose_id);
        }
        Ok(())
    }

    pub(crate) async fn store_scoped_fact_atomic(
        &self,
        scope: Scope,
        text: &str,
        tier: MemoryTier,
        category: Option<&str>,
        source: Option<&str>,
        mut provenance: MemoryProvenanceRecord,
    ) -> Result<FactId, MemoryServiceError> {
        let embedding = self.embed_single(text).await?;
        let mut fact = Fact::new(text, scope.clone());
        fact.tier = tier;
        fact.category = category.map(str::to_owned);
        fact.source = source.map(str::to_owned);
        fact.embedding = embedding.clone();
        provenance.fact_id = fact.id;
        provenance.validate_and_normalize();

        let candidates = gather_candidates(
            self.db.pool(),
            &self.vector_store,
            &self.mgi_repo,
            &scope,
            text,
            &embedding,
        )
        .await?;
        let _sk = scope_partition_key(&scope);
        commit_fact_atomically(
            self.db.pool(),
            &self.vector_store,
            fact,
            provenance,
            candidates,
            Some(text),
            source.unwrap_or("direct_store"),
        )
        .await
    }

    pub(crate) async fn store_default_fact(
        &self,
        persona_id: PersonaId,
        text: &str,
        tier: MemoryTier,
        category: Option<&str>,
        source: Option<&str>,
    ) -> Result<FactId, MemoryServiceError> {
        let prov = provenance_for_source(Some(persona_id), text, source, Uuid::nil(), Utc::now());
        self.store_scoped_fact_atomic(
            persona_scope(persona_id),
            text,
            tier,
            category,
            source,
            prov,
        )
        .await
    }

    pub(crate) async fn delete_persona_memory_mgi(
        &self,
        persona_id: PersonaId,
    ) -> Result<u64, MemoryServiceError> {
        let (scope, sk) = (persona_scope(persona_id), scope_key(persona_id));
        let _gate = self.vector_store.write_gate().lock().await;
        let mut tx = self
            .db
            .pool()
            .begin()
            .await
            .map_err(|e| engram::MemoryError::Database(e.to_string()))?;
        for q in [
            "DELETE FROM relationships WHERE org_id = ?1 AND user_id IS ?2",
            "DELETE FROM entities WHERE org_id = ?1 AND user_id IS ?2",
        ] {
            sqlx::query(q)
                .bind(&scope.org_id)
                .bind(scope.user_id.as_deref())
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }
        sqlx::query("DELETE FROM engram_vectors WHERE scope_key = ?1")
            .bind(&sk)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        let deleted = sqlx::query("DELETE FROM facts WHERE org_id = ?1 AND user_id IS ?2")
            .bind(&scope.org_id)
            .bind(scope.user_id.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?
            .rows_affected();
        MemoryIntegrityRepository::delete_scope_in_tx(&mut tx, &sk).await?;
        tx.commit().await.map_err(db_err)?;
        self.vector_store.purge_scope_in_memory(&sk)?;
        Ok(deleted)
    }

    /// Exposes Companion's MGI provenance, transition, conflict, and lineage repository.
    #[must_use]
    pub const fn mgi_repo(&self) -> &MemoryIntegrityRepository {
        &self.mgi_repo
    }

    pub(crate) async fn rollback_fact_ids_mgi(
        &self,
        ids: &[FactId],
    ) -> Result<u64, MemoryServiceError> {
        let mut removed = 0_u64;
        let now_str = Utc::now().to_rfc3339();
        for &id in ids {
            self.memory.fact_store().invalidate_fact(id).await?;
            self.memory.vector_store().delete(id).await?;
            sqlx::query(
                "UPDATE memory_fact_provenance SET invalidation_reason = 'rollback', updated_at = ?1 WHERE fact_id = ?2",
            )
            .bind(&now_str).bind(id.to_string()).execute(self.db.pool()).await.map_err(db_err)?;
            sqlx::query(
                "UPDATE memory_conflicts
                 SET status = 'dismissed', resolution_note = 'fact rolled back', resolved_at = ?1, updated_at = ?1
                 WHERE status = 'open' AND (fact_a_id = ?2 OR fact_b_id = ?2)",
            )
            .bind(&now_str).bind(id.to_string()).execute(self.db.pool()).await.map_err(db_err)?;
            removed += 1;
        }
        Ok(removed)
    }
}

fn db_err(e: impl std::fmt::Display) -> MemoryServiceError {
    engram::MemoryError::Database(e.to_string()).into()
}
