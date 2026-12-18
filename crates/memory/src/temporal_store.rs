//! Atomic single-transaction SQLite commit for Engram facts, vectors, provenance, and conflicts.

use chrono::Utc;
use companion_core::{
    ConflictKind, ConflictStatus, EPISTEMIC_METADATA_KEY, MemoryConflictRecord,
    MemoryProvenanceRecord, MemoryTransitionKind, MemoryTransitionRecord,
};
use companion_storage::MemoryIntegrityRepository;
use engram::{EmbeddingProvider, Fact, FactId, MemoryTier, Scope};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::error::MemoryServiceError;
use crate::extraction::gather_candidates;
use crate::temporal::{TemporalRelation, classify_temporal_relation};
use crate::vector_store::{
    ScopedSqliteVectorStore, compute_norm, encode_f32_blob, scope_partition_key,
};

/// Atomically commits a new fact, provenance, vector, transitions, and conflicts in 1 SQLite TX.
#[allow(clippy::too_many_arguments)]
pub async fn commit_fact_atomically(
    pool: &SqlitePool,
    vector_store: &ScopedSqliteVectorStore,
    mut new_fact: Fact,
    mut new_prov: MemoryProvenanceRecord,
    candidates: Vec<(Fact, Option<MemoryProvenanceRecord>, f32)>,
    user_text: Option<&str>,
    actor: &str,
) -> Result<FactId, MemoryServiceError> {
    let scope_key = scope_partition_key(&new_fact.scope);
    let now = new_fact.valid_from;
    new_prov.fact_id = new_fact.id;
    new_prov.validate_and_normalize();

    let mut supersede_targets: Vec<(Fact, String)> = Vec::new();
    let mut conflict_targets: Vec<(Fact, ConflictKind, f32, String)> = Vec::new();

    for (old_fact, old_prov_opt, sim) in candidates {
        if !old_fact.is_valid() || old_fact.superseded_by.is_some() {
            continue;
        }
        let old_prov = old_prov_opt.unwrap_or_else(|| {
            MemoryProvenanceRecord::legacy_unverified(
                old_fact.id,
                None,
                old_fact.source.clone(),
                old_fact.confidence,
                old_fact.created_at,
            )
        });
        match classify_temporal_relation(&old_fact.text, &new_fact.text, user_text, sim) {
            TemporalRelation::Unrelated => {}
            TemporalRelation::Duplicate { .. } => {
                if new_prov.authority_tier <= old_prov.authority_tier {
                    return Ok(old_fact.id);
                }
                if new_prov.can_supersede(
                    &old_prov,
                    now,
                    old_prov.source_timestamp.or(Some(old_fact.created_at)),
                ) {
                    supersede_targets
                        .push((old_fact, "higher-authority duplicate replacement".into()));
                }
            }
            TemporalRelation::Supersede { reason } => {
                if new_prov.can_supersede(
                    &old_prov,
                    now,
                    old_prov.source_timestamp.or(Some(old_fact.created_at)),
                ) {
                    supersede_targets.push((old_fact, reason));
                } else {
                    conflict_targets.push((
                        old_fact,
                        ConflictKind::SourceDisagreement,
                        sim,
                        "lower-authority update blocked from superseding higher truth".into(),
                    ));
                }
            }
            TemporalRelation::AmbiguousConflict { kind, reason } => {
                conflict_targets.push((old_fact, kind, sim, reason));
            }
        }
    }

    if let Some((first_old, _)) = supersede_targets.first() {
        new_fact.supersedes = Some(first_old.id);
    }
    if new_prov.epistemic_status.may_promote_to_knowledge() {
        for (old_fact, _) in &supersede_targets {
            if old_fact.tier == MemoryTier::Knowledge {
                new_fact.tier = MemoryTier::Knowledge;
            }
        }
    } else if new_fact.tier == MemoryTier::Knowledge {
        new_fact.tier = MemoryTier::Conversation;
    }
    new_fact.confidence = new_prov.confidence;
    if let Ok(ep_val) = serde_json::to_value(&new_prov) {
        new_fact
            .metadata
            .insert(EPISTEMIC_METADATA_KEY.to_owned(), ep_val);
    }

    let vec_meta =
        serde_json::json!({ "fact_id": new_fact.id.to_string(), "scope_key": scope_key });
    let emb = new_fact.embedding.clone();
    let norm = compute_norm(&emb);
    let blob = encode_f32_blob(&emb);
    let meta_json = serde_json::to_string(&new_fact.metadata).unwrap_or_else(|_| "{}".to_owned());
    let vec_meta_json = serde_json::to_string(&vec_meta).unwrap_or_else(|_| "{}".to_owned());
    let entity_refs_json =
        serde_json::to_string(&new_fact.entity_refs).unwrap_or_else(|_| "[]".to_owned());
    let now_str = now.to_rfc3339();
    let created_str = new_fact.created_at.to_rfc3339();

    let _gate = vector_store.write_gate().lock().await;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

    sqlx::query(
        "INSERT INTO facts (
            id, text, org_id, agent_id, user_id, session_id, tier, category, source, confidence,
            valid_from, invalid_at, created_at, entity_refs, supersedes, superseded_by,
            access_count, last_accessed, metadata
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 0, NULL, ?17)",
    )
    .bind(new_fact.id.to_string())
    .bind(&new_fact.text)
    .bind(&new_fact.scope.org_id)
    .bind(new_fact.scope.agent_id.as_deref())
    .bind(new_fact.scope.user_id.as_deref())
    .bind(new_fact.scope.session_id.as_deref())
    .bind(tier_str(new_fact.tier))
    .bind(new_fact.category.as_deref())
    .bind(new_fact.source.as_deref())
    .bind(new_fact.confidence.map(f64::from))
    .bind(&now_str)
    .bind(new_fact.invalid_at.map(|dt| dt.to_rfc3339()))
    .bind(&created_str)
    .bind(entity_refs_json)
    .bind(new_fact.supersedes.map(|id| id.to_string()))
    .bind(new_fact.superseded_by.map(|id| id.to_string()))
    .bind(meta_json)
    .execute(&mut *tx)
    .await
    .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

    MemoryIntegrityRepository::upsert_provenance_in_tx(&mut tx, &scope_key, &new_prov).await?;

    sqlx::query(
        "INSERT INTO engram_vectors (fact_id, scope_key, org_id, user_id, embedding_blob, norm, metadata_json, is_historical, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)
         ON CONFLICT(fact_id) DO UPDATE SET
           scope_key = excluded.scope_key, org_id = excluded.org_id, user_id = excluded.user_id,
           embedding_blob = excluded.embedding_blob, norm = excluded.norm,
           metadata_json = excluded.metadata_json, is_historical = 0, updated_at = excluded.updated_at",
    )
    .bind(new_fact.id.to_string())
    .bind(&scope_key)
    .bind(&new_fact.scope.org_id)
    .bind(new_fact.scope.user_id.as_deref())
    .bind(blob)
    .bind(f64::from(norm))
    .bind(vec_meta_json)
    .bind(&now_str)
    .execute(&mut *tx)
    .await
    .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

    if supersede_targets.is_empty() {
        MemoryIntegrityRepository::record_transition_in_tx(
            &mut tx,
            &MemoryTransitionRecord {
                id: Uuid::new_v4(),
                scope_key: scope_key.clone(),
                from_fact_id: None,
                to_fact_id: Some(new_fact.id),
                transition_kind: MemoryTransitionKind::Created,
                effective_at: now,
                recorded_at: Utc::now(),
                actor: actor.to_owned(),
                reason: "fact stored".to_owned(),
                evidence_message_id: new_prov.source_message_id,
                conflict_id: None,
                metadata_json: "{}".to_owned(),
            },
        )
        .await?;
    } else {
        for (old_fact, reason) in &supersede_targets {
            let new_id_str = new_fact.id.to_string();
            let old_id_str = old_fact.id.to_string();
            sqlx::query(
                "UPDATE facts SET invalid_at = ?1, superseded_by = ?2
                 WHERE id = ?3 AND org_id = ?4 AND user_id IS ?5 AND invalid_at IS NULL",
            )
            .bind(&now_str)
            .bind(&new_id_str)
            .bind(&old_id_str)
            .bind(&new_fact.scope.org_id)
            .bind(new_fact.scope.user_id.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

            sqlx::query(
                "UPDATE engram_vectors SET is_historical = 1, updated_at = ?1 WHERE fact_id = ?2",
            )
            .bind(&now_str)
            .bind(&old_id_str)
            .execute(&mut *tx)
            .await
            .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

            MemoryIntegrityRepository::mark_invalidation_reason_in_tx(
                &mut tx,
                &scope_key,
                old_fact.id,
                "superseded",
                now,
            )
            .await?;
            MemoryIntegrityRepository::dismiss_conflicts_for_fact_in_tx(
                &mut tx,
                &scope_key,
                old_fact.id,
                "resolved by supersession",
                now,
            )
            .await?;
            MemoryIntegrityRepository::record_transition_in_tx(
                &mut tx,
                &MemoryTransitionRecord {
                    id: Uuid::new_v4(),
                    scope_key: scope_key.clone(),
                    from_fact_id: Some(old_fact.id),
                    to_fact_id: Some(new_fact.id),
                    transition_kind: MemoryTransitionKind::Supersede,
                    effective_at: now,
                    recorded_at: Utc::now(),
                    actor: actor.to_owned(),
                    reason: reason.clone(),
                    evidence_message_id: new_prov.source_message_id,
                    conflict_id: None,
                    metadata_json: "{}".to_owned(),
                },
            )
            .await?;
        }
    }

    for (conflict_fact, kind, sim, reason) in conflict_targets {
        MemoryIntegrityRepository::record_conflict_in_tx(
            &mut tx,
            &MemoryConflictRecord {
                id: Uuid::new_v4(),
                scope_key: scope_key.clone(),
                fact_a_id: conflict_fact.id,
                fact_b_id: new_fact.id,
                conflict_kind: kind,
                status: ConflictStatus::Open,
                similarity_score: Some(sim),
                detector: actor.to_owned(),
                reason,
                winning_fact_id: None,
                resolution_note: None,
                detected_at: now,
                resolved_at: None,
                updated_at: now,
            },
        )
        .await?;
    }

    tx.commit()
        .await
        .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

    vector_store.insert_in_memory_after_commit(&scope_key, new_fact.id, emb, vec_meta, false)?;
    for (old_fact, _) in supersede_targets {
        let _ = vector_store.move_to_historical_in_memory(&scope_key, old_fact.id);
    }

    Ok(new_fact.id)
}

/// Embeds items in batches of 32 and commits each with atomic temporal reconciliation.
#[allow(clippy::type_complexity)]
pub(crate) async fn store_facts_batch_in_scope(
    pool: &SqlitePool,
    vector_store: &ScopedSqliteVectorStore,
    embedder: &dyn EmbeddingProvider,
    mgi_repo: &MemoryIntegrityRepository,
    scope: &Scope,
    items: Vec<(
        String,
        MemoryTier,
        Option<String>,
        Option<String>,
        MemoryProvenanceRecord,
    )>,
) -> Result<Vec<FactId>, MemoryServiceError> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let mut ids = Vec::with_capacity(items.len());
    for chunk in items.chunks(32) {
        let refs: Vec<&str> = chunk.iter().map(|(t, ..)| t.as_str()).collect();
        let embs = embedder.embed(&refs).await?;
        for ((text, tier, cat, src, mut prov), emb) in chunk.iter().cloned().zip(embs) {
            let ts = prov.source_timestamp.unwrap_or(prov.extracted_at);
            let mut fact = Fact::new(&text, scope.clone());
            fact.tier = tier;
            fact.category = cat;
            fact.source = src;
            fact.valid_from = ts;
            fact.created_at = Utc::now();
            fact.embedding = emb.clone();
            prov.fact_id = fact.id;
            let cands =
                gather_candidates(pool, vector_store, mgi_repo, scope, &fact.text, &emb).await?;
            let id =
                commit_fact_atomically(pool, vector_store, fact, prov, cands, Some(&text), "store")
                    .await?;
            ids.push(id);
        }
    }
    Ok(ids)
}

pub(crate) fn tier_str(tier: MemoryTier) -> &'static str {
    match tier {
        MemoryTier::Working => "working",
        MemoryTier::Conversation => "conversation",
        MemoryTier::Knowledge => "knowledge",
    }
}
