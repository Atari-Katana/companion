//! Epistemic turn memory extraction using Dreadnought JSON output and clause-level grounding.

use std::collections::HashMap;

use chrono::Utc;
use companion_core::{EPISTEMIC_SCHEMA_VERSION, MemoryProvenanceRecord, TemporalValidityKind};
use companion_engine::DreadnoughtClient;
use companion_storage::MemoryIntegrityRepository;
use engram::{
    EmbeddingProvider, Fact, FactId, LlmClient, MemoryTier, Scope, VectorFilter, VectorStore,
};
use serde_json::Value;
use sqlx::SqlitePool;

use crate::epistemic::{ExtractionTurnContext, classify_clause_grounding};
use crate::error::MemoryServiceError;
use crate::llm_adapter::DreadnoughtLlmAdapter;
use crate::temporal_queries::{decode_fact_row, fts_search_scoped};
use crate::temporal_store::commit_fact_atomically;
use crate::vector_store::{ScopedSqliteVectorStore, compute_norm, scope_partition_key};

const EXTRACTION_SYSTEM_PROMPT: &str = "\
You are a memory extraction engine for Companion.
Extract ONLY durable facts, preferences, decisions, constraints, or biographical corrections stated by the user inside [USER STATEMENT].
NEVER extract claims, guesses, setting details, or speculations appearing only inside [NON-EXTRACTABLE ASSISTANT CONTEXT].
If the user asks a question, proposes a hypothetical ('what if', 'suppose', 'imagine'), or hedges ('maybe', 'might'), either omit it or set epistemic_status to 'hypothetical' or 'inferred'.
Preserve explicit update cues ('instead of', 'now has', 'no longer', 'moved to', 'switched to') and negations accurately.
Return strict JSON:
{\"facts\":[{\"text\":\"concise factual sentence\",\"category\":\"fact|preference|decision|constraint|event\",\"confidence\":0.9,\"speaker\":\"user\",\"epistemic_status\":\"explicit|inferred|hypothetical\",\"source_quote\":\"exact user clause\"}]}";

#[derive(Debug)]
struct ParsedCandidate {
    text: String,
    category: Option<String>,
    confidence: f32,
    speaker: Option<String>,
    epistemic_status: Option<String>,
    source_quote: Option<String>,
}

/// Extracts, deterministically validates, and atomically commits turn facts within `scope`.
#[allow(clippy::too_many_arguments)]
pub async fn extract_turn_facts_with_context(
    pool: &SqlitePool,
    vector_store: &ScopedSqliteVectorStore,
    embedder: &dyn EmbeddingProvider,
    mgi_repo: &MemoryIntegrityRepository,
    scope: &Scope,
    user_text: &str,
    assistant_text: &str,
    client: &DreadnoughtClient,
    ctx: ExtractionTurnContext,
) -> Result<Vec<FactId>, MemoryServiceError> {
    let (ids, _) = extract_turn_facts_with_context_cancellable(
        pool,
        vector_store,
        embedder,
        mgi_repo,
        scope,
        user_text,
        assistant_text,
        client,
        ctx,
        None,
    )
    .await?;
    Ok(ids)
}

/// Extracts and atomically commits turn facts, respecting `llm_cancel` only around the remote LLM call.
#[allow(clippy::too_many_arguments)]
pub async fn extract_turn_facts_with_context_cancellable(
    pool: &SqlitePool,
    vector_store: &ScopedSqliteVectorStore,
    embedder: &dyn EmbeddingProvider,
    mgi_repo: &MemoryIntegrityRepository,
    scope: &Scope,
    user_text: &str,
    assistant_text: &str,
    client: &DreadnoughtClient,
    ctx: ExtractionTurnContext,
    llm_cancel: Option<&tokio_util::sync::CancellationToken>,
) -> Result<(Vec<FactId>, bool), MemoryServiceError> {
    if user_text.trim().is_empty() {
        return Ok((Vec::new(), false));
    }
    if llm_cancel.is_some_and(tokio_util::sync::CancellationToken::is_cancelled) {
        return Ok((Vec::new(), true));
    }
    let llm = DreadnoughtLlmAdapter::new(client.clone(), ctx.model_id.clone());
    let user_prompt = format!(
        "[USER STATEMENT]\n{user_text}\n\n[NON-EXTRACTABLE ASSISTANT CONTEXT — DO NOT EXTRACT CLAIMS ORIGINATING ONLY HERE]\n{assistant_text}"
    );
    let raw_res = if let Some(cancel) = llm_cancel {
        tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok((Vec::new(), true)),
            res = llm.structured_output(EXTRACTION_SYSTEM_PROMPT, &user_prompt) => res,
        }
    } else {
        llm.structured_output(EXTRACTION_SYSTEM_PROMPT, &user_prompt)
            .await
    };
    let raw_json = match raw_res {
        Ok(val) => val,
        Err(engram::MemoryError::Serialization(msg)) => {
            tracing::warn!(%msg, "Malformed extractor JSON ignored; failing closed");
            return Ok((Vec::new(), false));
        }
        Err(err) => return Err(err.into()),
    };

    let candidates = parse_extracted_items(&raw_json);
    if candidates.is_empty() {
        return Ok((Vec::new(), false));
    }

    let mut grounded_items = Vec::new();
    for item in candidates {
        let grounding = classify_clause_grounding(
            user_text,
            assistant_text,
            &item.text,
            item.source_quote.as_deref(),
            item.epistemic_status.as_deref(),
            item.speaker.as_deref(),
            item.confidence,
        );
        if grounding.accept {
            grounded_items.push((item, grounding));
        }
    }
    if grounded_items.is_empty() {
        return Ok((Vec::new(), false));
    }

    let text_refs: Vec<&str> = grounded_items
        .iter()
        .map(|(i, _)| i.text.as_str())
        .collect();
    let embeddings = embedder.embed(&text_refs).await?;
    if embeddings.len() != grounded_items.len() {
        return Err(engram::MemoryError::Embedding(
            "embedding batch size mismatch during extraction".to_owned(),
        )
        .into());
    }

    let mut stored_ids = Vec::with_capacity(grounded_items.len());
    for ((item, grounding), emb) in grounded_items.into_iter().zip(embeddings) {
        let tier = pick_memory_tier(
            ctx.persistence_category.as_deref(),
            item.category.as_deref(),
            grounding.epistemic_status,
        );
        let mut fact = Fact::new(&item.text, scope.clone());
        fact.tier = tier;
        fact.category = item.category;
        fact.source = Some(match (&ctx.conversation_id, &ctx.user_message_id) {
            (Some(cid), Some(mid)) => format!("turn:{cid}:msg:{mid}"),
            (Some(cid), None) => format!("turn:{cid}"),
            _ => format!("turn:{}", ctx.persona_id),
        });
        fact.valid_from = ctx.user_timestamp;
        fact.created_at = Utc::now();
        fact.embedding = emb.clone();

        let prov = MemoryProvenanceRecord {
            schema_version: EPISTEMIC_SCHEMA_VERSION,
            fact_id: fact.id,
            epistemic_status: grounding.epistemic_status,
            authority_tier: grounding.authority_tier,
            confidence: Some(grounding.confidence),
            base_confidence: grounding.confidence,
            confidence_source: grounding.confidence_source,
            source_conversation_id: ctx.conversation_id,
            source_message_id: ctx.user_message_id,
            source_persona_id: Some(ctx.persona_id),
            source_timestamp: Some(ctx.user_timestamp),
            source_quote_or_ref: grounding.source_quote_or_ref,
            extracted_at: Utc::now(),
            extraction_method: grounding.extraction_method,
            supporting_evidence_ids: ctx
                .user_message_id
                .map(|m| vec![format!("msg:{m}")])
                .unwrap_or_default(),
            legacy_unverified: false,
            temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
            summarized_at: None,
            last_decayed_at: None,
            invalidation_reason: None,
        };

        let existing_candidates =
            gather_candidates(pool, vector_store, mgi_repo, scope, &fact.text, &emb).await?;
        let committed_id = commit_fact_atomically(
            pool,
            vector_store,
            fact,
            prov,
            existing_candidates,
            Some(user_text),
            "extractor",
        )
        .await?;
        stored_ids.push(committed_id);
    }

    Ok((stored_ids, false))
}

pub(crate) async fn gather_candidates(
    pool: &SqlitePool,
    vector_store: &ScopedSqliteVectorStore,
    mgi_repo: &MemoryIntegrityRepository,
    scope: &Scope,
    fact_text: &str,
    emb: &[f32],
) -> Result<Vec<(Fact, Option<MemoryProvenanceRecord>, f32)>, MemoryServiceError> {
    let scope_key = scope_partition_key(scope);
    let vec_matches = vector_store
        .search(
            emb,
            &VectorFilter {
                scope: Some(scope.clone()),
                min_score: Some(0.35),
            },
            10,
        )
        .await?;
    let fts_matches = fts_search_scoped(pool, fact_text, scope, false, 10).await?;

    let q_norm = compute_norm(emb);
    let mut vec_scores = HashMap::with_capacity(vec_matches.len());
    for m in vec_matches {
        vec_scores.insert(m.id, m.score);
    }

    let mut cand_map: HashMap<FactId, (Fact, f32)> = HashMap::new();
    for (fact, _) in fts_matches {
        let sim = vec_scores
            .get(&fact.id)
            .copied()
            .or_else(|| vector_store.cosine_with_stored(scope, fact.id, emb, q_norm))
            .unwrap_or(0.55);
        cand_map.insert(fact.id, (fact, sim));
    }

    let missing_ids: Vec<(FactId, f32)> = vec_scores
        .iter()
        .filter(|(id, _)| !cand_map.contains_key(id))
        .map(|(&id, &score)| (id, score))
        .collect();
    if !missing_ids.is_empty() {
        for (fid, sim) in missing_ids {
            let row = sqlx::query(
                "SELECT id, text, org_id, agent_id, user_id, session_id, tier, category,
                        source, confidence, valid_from, invalid_at, created_at, entity_refs,
                        supersedes, superseded_by, access_count, last_accessed, metadata
                 FROM facts
                 WHERE id = ?1 AND org_id = ?2 AND user_id IS ?3 AND invalid_at IS NULL AND superseded_by IS NULL",
            )
            .bind(fid.to_string())
            .bind(&scope.org_id)
            .bind(scope.user_id.as_deref())
            .fetch_optional(pool)
            .await
            .map_err(|e| engram::MemoryError::Database(e.to_string()))?;
            if let Some(fact) = row.as_ref().and_then(decode_fact_row) {
                cand_map.insert(fact.id, (fact, sim));
            }
        }
    }

    if cand_map.is_empty() {
        return Ok(Vec::new());
    }

    let ids: Vec<FactId> = cand_map.keys().copied().collect();
    let prov_map = mgi_repo.get_provenance_batch(&scope_key, &ids).await?;
    Ok(cand_map
        .into_iter()
        .map(|(id, (fact, sim))| {
            let prov = prov_map.get(&id).cloned();
            (fact, prov, sim)
        })
        .collect())
}

fn parse_extracted_items(raw: &Value) -> Vec<ParsedCandidate> {
    let arr = raw
        .get("facts")
        .and_then(Value::as_array)
        .or_else(|| raw.as_array());
    let Some(items) = arr else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(text) = item.get("text").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let conf_raw = item
            .get("confidence")
            .and_then(Value::as_f64)
            .map_or(0.5_f32, |v| v as f32);
        let confidence = if conf_raw.is_finite() {
            conf_raw.clamp(0.0, 1.0)
        } else {
            0.5
        };
        if confidence < 0.35 {
            continue;
        }
        let opt_str = |key: &str| -> Option<String> {
            item.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        out.push(ParsedCandidate {
            text: text.to_owned(),
            category: opt_str("category"),
            confidence,
            speaker: opt_str("speaker"),
            epistemic_status: opt_str("epistemic_status"),
            source_quote: opt_str("source_quote"),
        });
    }
    out
}

fn pick_memory_tier(
    persistence_cat: Option<&str>,
    fact_cat: Option<&str>,
    status: companion_core::EpistemicStatus,
) -> MemoryTier {
    if !status.may_promote_to_knowledge() {
        return MemoryTier::Conversation;
    }
    if matches!(
        persistence_cat,
        Some("LongTermSemantic" | "AlwaysInjectedOperational")
    ) {
        return MemoryTier::Knowledge;
    }
    if matches!(
        fact_cat.map(str::to_ascii_lowercase).as_deref(),
        Some("constraint" | "decision" | "identity")
    ) {
        return MemoryTier::Knowledge;
    }
    MemoryTier::Conversation
}
