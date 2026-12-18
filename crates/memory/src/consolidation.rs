//! Companion-owned evidence-preserving memory consolidation (decay, promotion, dedup, summarize, reflect).

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use companion_core::tuning::current_tuning;
use companion_core::{
    AuthorityTier, EpistemicStatus, MemoryEvidenceLink, MemoryEvidenceRelation,
    MemoryProvenanceRecord, MemoryTransitionKind, MemoryTransitionRecord, PersonaId,
};
use companion_storage::MemoryIntegrityRepository;
use engram::{ConsolidationResult, Fact, FactId, LlmClient, MemoryTier, Scope};
use uuid::Uuid;

use crate::consolidation_synth::{
    fetch_reflected_source_ids, run_evidence_reflect, run_evidence_summarize,
};
use crate::error::MemoryServiceError;
use crate::service::{EngramMemoryService, persona_scope, scope_key};

/// Executes Companion-owned consolidation preserving provenance, authority bounds, and non-compounding decay.
pub async fn consolidate_persona_mgi(
    svc: &EngramMemoryService,
    persona_id: PersonaId,
    llm: Option<&dyn LlmClient>,
) -> Result<ConsolidationResult, MemoryServiceError> {
    let scope = persona_scope(persona_id);
    let sk = scope_key(persona_id);
    let mem_cfg = current_tuning().memory.clone();
    let summarize_threshold = (mem_cfg.consolidation_summarize_threshold as usize).max(1);
    let reflect_min_facts = (mem_cfg.consolidation_reflect_min_facts as usize).max(1);
    let now = Utc::now();

    let mut res = ConsolidationResult {
        facts_decayed: 0,
        facts_archived: 0,
        facts_promoted: 0,
        facts_deduped: 0,
        facts_summarized: 0,
        insights_generated: 0,
        llm_calls_used: 0,
    };

    let all_facts = svc.list_scoped_facts_all(scope.clone(), None).await?;
    if all_facts.is_empty() {
        return Ok(res);
    }
    let ids: Vec<FactId> = all_facts.iter().map(|f| f.id).collect();
    let prov_map = svc.mgi_repo.get_provenance_batch(&sk, &ids).await?;

    res.facts_decayed = apply_non_compounding_decay(svc, &sk, &all_facts, &prov_map, now).await?;
    res.facts_promoted =
        apply_epistemic_promotion(svc, &scope, &sk, &all_facts, &prov_map, now).await?;

    let (deduped, invalidated_ids) =
        apply_lineage_dedup(svc, &scope, &sk, &all_facts, &prov_map, now).await?;
    res.facts_deduped = deduped;

    if let Some(llm_client) = llm {
        let all_facts = svc.list_scoped_facts_all(scope.clone(), None).await?;
        let refresh_ids: Vec<FactId> = all_facts.iter().map(|f| f.id).collect();
        let mut active_prov = svc.mgi_repo.get_provenance_batch(&sk, &refresh_ids).await?;
        let conv_unsummarized: Vec<Fact> = all_facts
            .iter()
            .filter(|f| {
                f.tier == MemoryTier::Conversation
                    && !invalidated_ids.contains(&f.id)
                    && !is_synthesis_source(f.source.as_deref())
                    && active_prov
                        .get(&f.id)
                        .is_none_or(|p| p.summarized_at.is_none())
            })
            .cloned()
            .collect();

        if conv_unsummarized.len() >= summarize_threshold {
            let (sum_cnt, calls) = run_evidence_summarize(
                svc,
                &scope,
                &sk,
                &conv_unsummarized,
                &active_prov,
                llm_client,
                now,
            )
            .await?;
            res.facts_summarized += sum_cnt;
            res.llm_calls_used += calls;
            let ids_now: Vec<FactId> = all_facts.iter().map(|f| f.id).collect();
            active_prov = svc.mgi_repo.get_provenance_batch(&sk, &ids_now).await?;
        }

        let reflected_sources = fetch_reflected_source_ids(svc, &sk).await?;
        let unreflected_knowledge: Vec<Fact> = all_facts
            .iter()
            .filter(|f| {
                f.tier == MemoryTier::Knowledge
                    && !invalidated_ids.contains(&f.id)
                    && !is_synthesis_source(f.source.as_deref())
                    && !reflected_sources.contains(&f.id)
                    && active_prov.get(&f.id).is_some_and(|p| {
                        !matches!(
                            p.epistemic_status,
                            EpistemicStatus::Hypothetical | EpistemicStatus::Unknown
                        ) && !p.legacy_unverified
                    })
            })
            .cloned()
            .collect();

        if unreflected_knowledge.len() >= reflect_min_facts {
            let (ins_cnt, calls) = run_evidence_reflect(
                svc,
                &scope,
                &sk,
                &unreflected_knowledge,
                &active_prov,
                llm_client,
                now,
            )
            .await?;
            res.insights_generated += ins_cnt;
            res.llm_calls_used += calls;
        }
    }

    Ok(res)
}

async fn apply_non_compounding_decay(
    svc: &EngramMemoryService,
    sk: &str,
    facts: &[Fact],
    prov_map: &HashMap<Uuid, MemoryProvenanceRecord>,
    now: DateTime<Utc>,
) -> Result<usize, MemoryServiceError> {
    let mut updated = 0usize;
    let mut tx = svc.db.pool().begin().await?;
    for fact in facts {
        let Some(prov) = prov_map.get(&fact.id) else {
            continue;
        };
        let age_days = (now - fact.created_at).num_seconds().max(0) as f32 / 86_400.0;
        let mut target_conf = prov.base_confidence * (-0.01 * age_days).exp();
        if matches!(
            prov.epistemic_status,
            EpistemicStatus::Explicit | EpistemicStatus::Verified
        ) {
            target_conf = target_conf.max(0.75_f32.min(prov.base_confidence));
        }
        let max_ceil = if prov.legacy_unverified {
            EpistemicStatus::Unknown.confidence_ceiling()
        } else {
            prov.epistemic_status.confidence_ceiling()
        };
        target_conf = target_conf.clamp(0.05, max_ceil.max(0.05));
        let current_conf = prov.confidence.unwrap_or(prov.base_confidence);
        if (target_conf - current_conf).abs() > 0.002 {
            MemoryIntegrityRepository::update_decay_in_tx(&mut tx, sk, fact.id, target_conf, now)
                .await?;
            sqlx::query("UPDATE facts SET confidence = ?1 WHERE id = ?2")
                .bind(f64::from(target_conf))
                .bind(fact.id.to_string())
                .execute(&mut *tx)
                .await?;
            updated += 1;
        }
    }
    tx.commit().await?;
    Ok(updated)
}

async fn apply_epistemic_promotion(
    svc: &EngramMemoryService,
    scope: &Scope,
    sk: &str,
    facts: &[Fact],
    prov_map: &HashMap<Uuid, MemoryProvenanceRecord>,
    now: DateTime<Utc>,
) -> Result<usize, MemoryServiceError> {
    const PROMOTE_ACCESS_THRESHOLD: u64 = 3;
    let mut promoted = 0usize;
    let mut tx = svc.db.pool().begin().await?;
    for fact in facts {
        if fact.tier != MemoryTier::Conversation || fact.access_count < PROMOTE_ACCESS_THRESHOLD {
            continue;
        }
        let Some(prov) = prov_map.get(&fact.id) else {
            continue;
        };
        if !prov.epistemic_status.may_promote_to_knowledge() {
            continue;
        }
        let res = sqlx::query(
            "UPDATE facts SET tier = 'knowledge' WHERE id = ?1 AND org_id = ?2 AND user_id IS ?3 AND tier = 'conversation'",
        )
        .bind(fact.id.to_string())
        .bind(&scope.org_id)
        .bind(scope.user_id.as_deref())
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() > 0 {
            MemoryIntegrityRepository::record_transition_in_tx(
                &mut tx,
                &MemoryTransitionRecord {
                    id: Uuid::new_v4(),
                    scope_key: sk.to_owned(),
                    from_fact_id: None,
                    to_fact_id: Some(fact.id),
                    transition_kind: MemoryTransitionKind::Refine,
                    effective_at: now,
                    recorded_at: now,
                    actor: "consolidation".to_owned(),
                    reason: "epistemic-eligible access promotion".to_owned(),
                    evidence_message_id: prov.source_message_id,
                    conflict_id: None,
                    metadata_json: "{}".to_owned(),
                },
            )
            .await?;
            promoted += 1;
        }
    }
    tx.commit().await?;
    Ok(promoted)
}

async fn apply_lineage_dedup(
    svc: &EngramMemoryService,
    scope: &Scope,
    sk: &str,
    facts: &[Fact],
    prov_map: &HashMap<Uuid, MemoryProvenanceRecord>,
    now: DateTime<Utc>,
) -> Result<(usize, HashSet<FactId>), MemoryServiceError> {
    let mut groups: HashMap<String, Vec<&Fact>> = HashMap::new();
    for f in facts {
        if f.is_valid() && f.superseded_by.is_none() {
            groups.entry(normalize_alnum(&f.text)).or_default().push(f);
        }
    }
    let mut to_merge: Vec<(FactId, FactId)> = Vec::new();
    for mut group in groups.into_values() {
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|a, b| {
            let ta = prov_map
                .get(&a.id)
                .map_or(AuthorityTier::Unknown, |p| p.authority_tier);
            let tb = prov_map
                .get(&b.id)
                .map_or(AuthorityTier::Unknown, |p| p.authority_tier);
            tb.cmp(&ta)
                .then_with(|| a.created_at.cmp(&b.created_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        let winner = group[0].id;
        for dup in group.into_iter().skip(1) {
            to_merge.push((winner, dup.id));
        }
    }
    if to_merge.is_empty() {
        return Ok((0, HashSet::new()));
    }

    let now_str = now.to_rfc3339();
    let _gate = svc.vector_store.write_gate().lock().await;
    let mut tx = svc.db.pool().begin().await?;
    let mut removed = HashSet::new();

    for (winner_id, dup_id) in &to_merge {
        sqlx::query(
            "UPDATE facts SET invalid_at = ?1, superseded_by = ?2
             WHERE id = ?3 AND org_id = ?4 AND user_id IS ?5 AND invalid_at IS NULL",
        )
        .bind(&now_str)
        .bind(winner_id.to_string())
        .bind(dup_id.to_string())
        .bind(&scope.org_id)
        .bind(scope.user_id.as_deref())
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE engram_vectors SET is_historical = 1, updated_at = ?1 WHERE fact_id = ?2",
        )
        .bind(&now_str)
        .bind(dup_id.to_string())
        .execute(&mut *tx)
        .await?;

        MemoryIntegrityRepository::mark_invalidation_reason_in_tx(
            &mut tx, sk, *dup_id, "deduped", now,
        )
        .await?;
        MemoryIntegrityRepository::record_evidence_links_in_tx(
            &mut tx,
            &[MemoryEvidenceLink {
                derived_fact_id: *winner_id,
                source_fact_id: *dup_id,
                scope_key: sk.to_owned(),
                relation: MemoryEvidenceRelation::DedupMerged,
                created_at: now,
            }],
        )
        .await?;
        MemoryIntegrityRepository::record_transition_in_tx(
            &mut tx,
            &MemoryTransitionRecord {
                id: Uuid::new_v4(),
                scope_key: sk.to_owned(),
                from_fact_id: Some(*dup_id),
                to_fact_id: Some(*winner_id),
                transition_kind: MemoryTransitionKind::DedupMerge,
                effective_at: now,
                recorded_at: now,
                actor: "consolidation".to_owned(),
                reason: "normalized duplicate merged preserving provenance".to_owned(),
                evidence_message_id: None,
                conflict_id: None,
                metadata_json: "{}".to_owned(),
            },
        )
        .await?;
        removed.insert(*dup_id);
    }
    tx.commit().await?;

    for (_, dup_id) in to_merge {
        let _ = svc.vector_store.move_to_historical_in_memory(sk, dup_id);
    }
    Ok((removed.len(), removed))
}

fn is_synthesis_source(source: Option<&str>) -> bool {
    matches!(
        source,
        Some("consolidation:summarize" | "consolidation:reflect")
    )
}

fn normalize_alnum(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}
