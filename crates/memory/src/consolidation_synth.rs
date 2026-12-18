//! Evidence-preserving summarize and reflect synthesis helpers for consolidation.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use companion_core::{
    AuthorityTier, ConfidenceSource, EPISTEMIC_METADATA_KEY, EPISTEMIC_SCHEMA_VERSION,
    EpistemicStatus, ExtractionMethod, MemoryEvidenceLink, MemoryEvidenceRelation,
    MemoryProvenanceRecord, TemporalValidityKind,
};
use companion_storage::MemoryIntegrityRepository;
use engram::{Fact, FactId, LlmClient, MemoryTier, Scope};
use serde_json::Value;
use sqlx::Row;
use uuid::Uuid;

use crate::error::MemoryServiceError;
use crate::service::EngramMemoryService;
use crate::temporal_store::tier_str;
use crate::vector_store::{compute_norm, encode_f32_blob};

const SUMMARIZE_SYS: &str = "Summarize the listed conversational facts concisely without inventing details or causal links not stated. Return JSON: {\"summaries\": [\"...\"]}.";
const REFLECT_SYS: &str = "Synthesize high-level tentative observations strictly grounded in the listed facts without inventing claims. Return JSON: {\"insights\": [\"...\"]}.";

pub(crate) async fn run_evidence_summarize(
    svc: &EngramMemoryService,
    scope: &Scope,
    sk: &str,
    sources: &[Fact],
    prov_map: &HashMap<Uuid, MemoryProvenanceRecord>,
    llm: &dyn LlmClient,
    now: DateTime<Utc>,
) -> Result<(usize, usize), MemoryServiceError> {
    let mut summarized_total = 0usize;
    let mut llm_calls = 0usize;

    for chunk in sources.chunks(25) {
        if summarized_total > 0 && chunk.len() < 5 {
            break;
        }
        let listing = chunk
            .iter()
            .enumerate()
            .map(|(i, f)| format!("{}. {}", i + 1, f.text))
            .collect::<Vec<_>>()
            .join("\n");
        let raw = llm.structured_output(SUMMARIZE_SYS, &listing).await?;
        llm_calls += 1;

        let texts = parse_string_list(&raw, &["summaries", "items", "facts"]);
        if texts.is_empty() {
            continue;
        }
        let min_src_conf = chunk
            .iter()
            .map(|f| {
                prov_map
                    .get(&f.id)
                    .map(|p| p.confidence.unwrap_or(p.base_confidence))
                    .or(f.confidence)
                    .unwrap_or(0.50)
            })
            .fold(1.0_f32, f32::min);
        let any_legacy = chunk
            .iter()
            .any(|f| prov_map.get(&f.id).is_none_or(|p| p.legacy_unverified));
        let min_auth = chunk
            .iter()
            .map(|f| {
                prov_map
                    .get(&f.id)
                    .map_or(AuthorityTier::LegacyUnverified, |p| p.authority_tier)
            })
            .min()
            .unwrap_or(AuthorityTier::ModelInferred);
        let min_status = chunk
            .iter()
            .map(|f| {
                prov_map
                    .get(&f.id)
                    .map_or(EpistemicStatus::Unknown, |p| p.epistemic_status)
            })
            .min_by_key(|s| epistemic_rank(*s))
            .unwrap_or(EpistemicStatus::Unknown);
        let mut derived_status =
            if epistemic_rank(min_status) < epistemic_rank(EpistemicStatus::Inferred) {
                min_status
            } else {
                EpistemicStatus::Inferred
            };
        if any_legacy && epistemic_rank(EpistemicStatus::Unknown) < epistemic_rank(derived_status) {
            derived_status = EpistemicStatus::Unknown;
        }
        let auth_cap = if any_legacy {
            AuthorityTier::LegacyUnverified
        } else {
            AuthorityTier::ModelInferred
        };
        let derived_auth = min_auth.min(auth_cap);
        let max_ceil = derived_status
            .confidence_ceiling()
            .min(0.70)
            .min(min_src_conf);
        let derived_conf = (min_src_conf * 0.85).clamp(0.0, max_ceil);
        let src_ids: Vec<FactId> = chunk.iter().map(|f| f.id).collect();
        let src_id_strs: Vec<String> = src_ids.iter().map(ToString::to_string).collect();

        let ref_slice: Vec<&str> = texts.iter().map(String::as_str).collect();
        let embeddings = svc.embedder.embed(&ref_slice).await?;

        for (summary_text, emb) in texts.into_iter().zip(embeddings) {
            let mut fact = Fact::new(&summary_text, scope.clone());
            fact.tier = MemoryTier::Conversation;
            fact.category = Some("summary".to_owned());
            fact.source = Some("consolidation:summarize".to_owned());
            fact.confidence = Some(derived_conf);
            fact.embedding = emb;

            let prov = MemoryProvenanceRecord {
                schema_version: EPISTEMIC_SCHEMA_VERSION,
                fact_id: fact.id,
                epistemic_status: derived_status,
                authority_tier: derived_auth,
                confidence: Some(derived_conf),
                base_confidence: derived_conf,
                confidence_source: ConfidenceSource::ConsolidationSynthesis,
                source_conversation_id: None,
                source_message_id: None,
                source_persona_id: scope.user_id.as_deref().and_then(|s| s.parse().ok()),
                source_timestamp: Some(now),
                source_quote_or_ref: Some(format!("summary_of:{}_facts", src_ids.len())),
                extracted_at: now,
                extraction_method: ExtractionMethod::ConsolidationSummarize,
                supporting_evidence_ids: src_id_strs.clone(),
                legacy_unverified: any_legacy,
                temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
                summarized_at: None,
                last_decayed_at: None,
                invalidation_reason: None,
            };
            commit_synthesis_atomically(
                svc,
                sk,
                fact,
                prov,
                &src_ids,
                MemoryEvidenceRelation::Summarizes,
                "consolidation:summarize",
                true,
                now,
            )
            .await?;
        }
        summarized_total += chunk.len();
    }

    Ok((summarized_total, llm_calls))
}

pub(crate) async fn run_evidence_reflect(
    svc: &EngramMemoryService,
    scope: &Scope,
    sk: &str,
    sources: &[Fact],
    prov_map: &HashMap<Uuid, MemoryProvenanceRecord>,
    llm: &dyn LlmClient,
    now: DateTime<Utc>,
) -> Result<(usize, usize), MemoryServiceError> {
    let grounded_sources: Vec<&Fact> = sources
        .iter()
        .filter(|f| {
            prov_map.get(&f.id).is_some_and(|p| {
                !matches!(
                    p.epistemic_status,
                    EpistemicStatus::Hypothetical | EpistemicStatus::Unknown
                ) && !p.legacy_unverified
            })
        })
        .take(30)
        .collect();
    if grounded_sources.is_empty() {
        return Ok((0, 0));
    }
    let listing = grounded_sources
        .iter()
        .enumerate()
        .map(|(i, f)| format!("{}. {}", i + 1, f.text))
        .collect::<Vec<_>>()
        .join("\n");
    let raw = llm.structured_output(REFLECT_SYS, &listing).await?;
    let insights = parse_string_list(&raw, &["insights", "reflections", "summaries"]);
    if insights.is_empty() {
        return Ok((0, 1));
    }

    let min_src_conf = grounded_sources
        .iter()
        .map(|f| {
            prov_map
                .get(&f.id)
                .map(|p| p.confidence.unwrap_or(p.base_confidence))
                .or(f.confidence)
                .unwrap_or(0.50)
        })
        .fold(1.0_f32, f32::min);
    let min_auth = grounded_sources
        .iter()
        .map(|f| {
            prov_map
                .get(&f.id)
                .map_or(AuthorityTier::ModelInferred, |p| p.authority_tier)
        })
        .min()
        .unwrap_or(AuthorityTier::ModelInferred)
        .min(AuthorityTier::ModelInferred);
    let derived_conf = (min_src_conf * 0.65).clamp(0.0, 0.65_f32.min(min_src_conf));
    let src_ids: Vec<FactId> = grounded_sources.iter().map(|f| f.id).collect();
    let src_id_strs: Vec<String> = src_ids.iter().map(ToString::to_string).collect();

    let ref_slice: Vec<&str> = insights.iter().map(String::as_str).collect();
    let embeddings = svc.embedder.embed(&ref_slice).await?;
    let mut created = 0usize;

    for (insight_text, emb) in insights.into_iter().zip(embeddings) {
        let mut fact = Fact::new(&insight_text, scope.clone());
        fact.tier = MemoryTier::Conversation;
        fact.category = Some("reflection".to_owned());
        fact.source = Some("consolidation:reflect".to_owned());
        fact.confidence = Some(derived_conf);
        fact.embedding = emb;

        let prov = MemoryProvenanceRecord {
            schema_version: EPISTEMIC_SCHEMA_VERSION,
            fact_id: fact.id,
            epistemic_status: EpistemicStatus::Inferred,
            authority_tier: min_auth,
            confidence: Some(derived_conf),
            base_confidence: derived_conf,
            confidence_source: ConfidenceSource::ConsolidationSynthesis,
            source_conversation_id: None,
            source_message_id: None,
            source_persona_id: scope.user_id.as_deref().and_then(|s| s.parse().ok()),
            source_timestamp: Some(now),
            source_quote_or_ref: Some(format!("reflection_of:{}_facts", src_ids.len())),
            extracted_at: now,
            extraction_method: ExtractionMethod::ConsolidationReflect,
            supporting_evidence_ids: src_id_strs.clone(),
            legacy_unverified: false,
            temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
            summarized_at: None,
            last_decayed_at: None,
            invalidation_reason: None,
        };
        commit_synthesis_atomically(
            svc,
            sk,
            fact,
            prov,
            &src_ids,
            MemoryEvidenceRelation::InfersFrom,
            "consolidation:reflect",
            false,
            now,
        )
        .await?;
        created += 1;
    }

    Ok((created, 1))
}

#[allow(clippy::too_many_arguments)]
async fn commit_synthesis_atomically(
    svc: &EngramMemoryService,
    sk: &str,
    mut fact: Fact,
    mut prov: MemoryProvenanceRecord,
    src_ids: &[FactId],
    relation: MemoryEvidenceRelation,
    actor: &str,
    mark_summarized: bool,
    now: DateTime<Utc>,
) -> Result<FactId, MemoryServiceError> {
    prov.fact_id = fact.id;
    prov.validate_and_normalize();
    fact.confidence = prov.confidence;
    if let Ok(v) = serde_json::to_value(&prov) {
        fact.metadata.insert(EPISTEMIC_METADATA_KEY.to_owned(), v);
    }
    let vec_meta = serde_json::json!({ "fact_id": fact.id.to_string(), "scope_key": sk });
    let emb = fact.embedding.clone();
    let norm = compute_norm(&emb);
    let blob = encode_f32_blob(&emb);
    let meta_json = serde_json::to_string(&fact.metadata).unwrap_or_else(|_| "{}".to_owned());
    let vec_meta_json = serde_json::to_string(&vec_meta).unwrap_or_else(|_| "{}".to_owned());
    let entity_refs_json =
        serde_json::to_string(&fact.entity_refs).unwrap_or_else(|_| "[]".to_owned());
    let now_str = now.to_rfc3339();
    let links: Vec<MemoryEvidenceLink> = src_ids
        .iter()
        .map(|&sid| MemoryEvidenceLink {
            derived_fact_id: fact.id,
            source_fact_id: sid,
            scope_key: sk.to_owned(),
            relation,
            created_at: now,
        })
        .collect();

    let _gate = svc.vector_store.write_gate().lock().await;
    let mut tx = svc.db.pool().begin().await?;
    sqlx::query(
        "INSERT INTO facts (
            id, text, org_id, agent_id, user_id, session_id, tier, category, source, confidence,
            valid_from, invalid_at, created_at, entity_refs, supersedes, superseded_by,
            access_count, last_accessed, metadata
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL, ?12, ?13, NULL, NULL, 0, NULL, ?14)",
    )
    .bind(fact.id.to_string())
    .bind(&fact.text)
    .bind(&fact.scope.org_id)
    .bind(fact.scope.agent_id.as_deref())
    .bind(fact.scope.user_id.as_deref())
    .bind(fact.scope.session_id.as_deref())
    .bind(tier_str(fact.tier))
    .bind(fact.category.as_deref())
    .bind(fact.source.as_deref())
    .bind(fact.confidence.map(f64::from))
    .bind(&now_str)
    .bind(fact.created_at.to_rfc3339())
    .bind(entity_refs_json)
    .bind(meta_json)
    .execute(&mut *tx)
    .await?;

    MemoryIntegrityRepository::upsert_provenance_in_tx(&mut tx, sk, &prov).await?;
    sqlx::query(
        "INSERT INTO engram_vectors (fact_id, scope_key, org_id, user_id, embedding_blob, norm, metadata_json, is_historical, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)",
    )
    .bind(fact.id.to_string())
    .bind(sk)
    .bind(&fact.scope.org_id)
    .bind(fact.scope.user_id.as_deref())
    .bind(blob)
    .bind(f64::from(norm))
    .bind(vec_meta_json)
    .bind(&now_str)
    .execute(&mut *tx)
    .await?;
    MemoryIntegrityRepository::record_evidence_links_in_tx(&mut tx, &links).await?;
    if mark_summarized {
        MemoryIntegrityRepository::mark_summarized_in_tx(&mut tx, sk, src_ids, now).await?;
    }
    let _ = actor;
    tx.commit().await?;

    svc.vector_store
        .insert_in_memory_after_commit(sk, fact.id, emb, vec_meta, false)?;
    Ok(fact.id)
}

pub(crate) async fn fetch_reflected_source_ids(
    svc: &EngramMemoryService,
    sk: &str,
) -> Result<HashSet<FactId>, MemoryServiceError> {
    let rows = sqlx::query(
        "SELECT source_fact_id FROM memory_evidence_links WHERE scope_key = ?1 AND relation = ?2",
    )
    .bind(sk)
    .bind(MemoryEvidenceRelation::InfersFrom.as_str())
    .fetch_all(svc.db.pool())
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            r.try_get::<String, _>("source_fact_id")
                .ok()?
                .parse::<FactId>()
                .ok()
        })
        .collect())
}

fn parse_string_list(raw: &Value, keys: &[&str]) -> Vec<String> {
    for key in keys {
        if let Some(arr) = raw.get(*key).and_then(Value::as_array) {
            let parsed: Vec<String> = arr
                .iter()
                .filter_map(|v| {
                    v.as_str()
                        .or_else(|| v.get("text").and_then(Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                })
                .collect();
            if !parsed.is_empty() {
                return parsed;
            }
        }
    }
    Vec::new()
}

const fn epistemic_rank(status: EpistemicStatus) -> u8 {
    match status {
        EpistemicStatus::Hypothetical => 0,
        EpistemicStatus::Unknown => 1,
        EpistemicStatus::Inferred => 2,
        EpistemicStatus::Verified => 3,
        EpistemicStatus::Explicit => 4,
    }
}
