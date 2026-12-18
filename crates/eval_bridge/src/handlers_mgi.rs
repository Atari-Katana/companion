//! Evaluation bridge RPC handlers for MGI epistemic, temporal, conflict, and lineage APIs.

use chrono::{DateTime, Utc};
use companion_core::{
    AuthorityTier, ConfidenceSource, EPISTEMIC_SCHEMA_VERSION, EpistemicStatus, ExtractionMethod,
    MemoryProvenanceRecord, PersonaId, TemporalValidityKind,
};
use companion_memory::{DreadnoughtLlmAdapter, scope_key};
use engram::{FactId, MemoryTier};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::handlers_cognitive::resolve_persona_id;
use crate::handlers_conv::BridgeSession;

pub(crate) fn handle_mgi_op(
    session: &BridgeSession,
    op: &str,
    params: &Value,
) -> Result<Option<Value>, String> {
    let val = match op {
        "memory_recall_bundle" => {
            let pid = resolve_persona_id(session, params)?;
            let query = req_str(params, "query")?;
            let max_results = params
                .get("max_results")
                .and_then(Value::as_u64)
                .unwrap_or(8) as usize;
            let include_hist = params
                .get("include_historical_on_cue")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let bundle = session
                .runtime
                .block_on(session.runtime.memory().recall_evidence_for_turn(
                    pid,
                    query,
                    max_results,
                    include_hist,
                ))
                .map_err(|e| format!("recall_evidence_for_turn failed: {e}"))?;
            json!({
                "persona_id": pid,
                "current": bundle.current,
                "historical": bundle.historical,
                "open_conflicts": bundle.open_conflicts,
            })
        }
        "memory_fact_history" => {
            let pid = resolve_persona_id(session, params)?;
            let query = params.get("query").and_then(Value::as_str);
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
            let facts = session
                .runtime
                .block_on(
                    session
                        .runtime
                        .memory()
                        .list_fact_history(pid, query, limit),
                )
                .map_err(|e| format!("list_fact_history failed: {e}"))?;
            json!({ "persona_id": pid, "facts": facts })
        }
        "memory_recall_as_of" => {
            let pid = resolve_persona_id(session, params)?;
            let query = req_str(params, "query")?;
            let as_of_raw = req_str(params, "as_of")?;
            let as_of = DateTime::parse_from_rfc3339(as_of_raw)
                .map_err(|e| format!("invalid RFC3339 'as_of': {e}"))?
                .with_timezone(&Utc);
            let max_results = params
                .get("max_results")
                .and_then(Value::as_u64)
                .unwrap_or(8) as usize;
            let facts = session
                .runtime
                .block_on(
                    session
                        .runtime
                        .memory()
                        .recall_as_of(pid, query, as_of, max_results),
                )
                .map_err(|e| format!("recall_as_of failed: {e}"))?;
            json!({ "persona_id": pid, "facts": facts })
        }
        "memory_open_conflicts" => {
            let pid = resolve_persona_id(session, params)?;
            let conflicts = session
                .runtime
                .block_on(session.runtime.memory().list_open_conflicts(pid))
                .map_err(|e| format!("list_open_conflicts failed: {e}"))?;
            json!({ "persona_id": pid, "conflicts": conflicts })
        }
        "memory_list_provenance" => {
            let pid = resolve_persona_id(session, params)?;
            let query = params.get("query").and_then(Value::as_str);
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(200) as usize;
            let facts = session
                .runtime
                .block_on(
                    session
                        .runtime
                        .memory()
                        .list_fact_history(pid, query, limit),
                )
                .map_err(|e| format!("list_fact_history failed: {e}"))?;
            let ids: Vec<FactId> = facts.iter().map(|f| f.id).collect();
            let sk = scope_key(pid);
            let prov_map = session
                .runtime
                .block_on(
                    session
                        .runtime
                        .memory()
                        .mgi_repo()
                        .get_provenance_batch(&sk, &ids),
                )
                .map_err(|e| format!("get_provenance_batch failed: {e}"))?;
            let items: Vec<Value> = facts
                .into_iter()
                .map(|f| {
                    let prov = prov_map.get(&f.id);
                    json!({ "fact": f, "provenance": prov })
                })
                .collect();
            json!({ "persona_id": pid, "items": items })
        }
        "memory_evidence_links" => {
            let pid = resolve_persona_id(session, params)?;
            let sk = scope_key(pid);
            let fid_str = req_str(params, "fact_id")?;
            let fid =
                Uuid::parse_str(fid_str).map_err(|e| format!("invalid uuid 'fact_id': {e}"))?;
            let links = session
                .runtime
                .block_on(
                    session
                        .runtime
                        .memory()
                        .mgi_repo()
                        .list_evidence_links_for_derived(&sk, fid),
                )
                .map_err(|e| format!("list_evidence_links_for_derived failed: {e}"))?;
            json!({ "fact_id": fid, "links": links })
        }
        "memory_store_provenance_fact" => handle_store_prov_fact(session, params)?,
        "memory_consolidate_with_llm" => {
            let pid = resolve_persona_id(session, params)?;
            let model_id = params
                .get("model_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| session.runtime.config().engine.model_id.clone());
            let adapter = DreadnoughtLlmAdapter::new(session.runtime.client().clone(), model_id);
            let res = session
                .runtime
                .block_on(
                    session
                        .runtime
                        .memory()
                        .consolidate_persona(pid, Some(&adapter)),
                )
                .map_err(|e| format!("consolidate_persona failed: {e}"))?;
            json!({
                "facts_decayed": res.facts_decayed,
                "facts_promoted": res.facts_promoted,
                "facts_deduped": res.facts_deduped,
                "facts_summarized": res.facts_summarized,
            })
        }
        "memory_seed_bulk" => handle_seed_bulk(session, params)?,
        _ => return Ok(None),
    };
    Ok(Some(val))
}

fn req_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string parameter '{key}'"))
}

fn parse_tier(raw: Option<&str>) -> MemoryTier {
    match raw {
        Some("working") => MemoryTier::Working,
        Some("knowledge") => MemoryTier::Knowledge,
        _ => MemoryTier::Conversation,
    }
}

fn parse_authority(raw: Option<&str>, status: EpistemicStatus, legacy: bool) -> AuthorityTier {
    if legacy {
        return AuthorityTier::LegacyUnverified;
    }
    match raw.map(str::to_ascii_lowercase).as_deref() {
        Some("user_explicit") => AuthorityTier::UserExplicit,
        Some("verified_evidence") => AuthorityTier::VerifiedEvidence,
        Some("agent_tool_asserted") => AuthorityTier::AgentToolAsserted,
        Some("model_inferred") => AuthorityTier::ModelInferred,
        Some("hypothetical_speculative") => AuthorityTier::HypotheticalSpeculative,
        Some("legacy_unverified") => AuthorityTier::LegacyUnverified,
        Some("unknown") => AuthorityTier::Unknown,
        _ => match status {
            EpistemicStatus::Explicit => AuthorityTier::UserExplicit,
            EpistemicStatus::Verified => AuthorityTier::VerifiedEvidence,
            EpistemicStatus::Inferred => AuthorityTier::ModelInferred,
            EpistemicStatus::Hypothetical => AuthorityTier::HypotheticalSpeculative,
            EpistemicStatus::Unknown => AuthorityTier::Unknown,
        },
    }
}

fn build_prov(pid: PersonaId, item: &Value, text: &str) -> MemoryProvenanceRecord {
    let legacy = item
        .get("legacy_unverified")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let status = if legacy {
        EpistemicStatus::Unknown
    } else {
        item.get("epistemic_status")
            .and_then(Value::as_str)
            .and_then(EpistemicStatus::parse)
            .unwrap_or(EpistemicStatus::Explicit)
    };
    let authority = parse_authority(
        item.get("authority_tier").and_then(Value::as_str),
        status,
        legacy,
    );
    let raw_conf = item
        .get("confidence")
        .and_then(Value::as_f64)
        .map_or_else(|| status.confidence_ceiling().min(0.9), |v| v as f32);
    let conf = raw_conf.clamp(0.0, status.confidence_ceiling());
    let now = Utc::now();
    MemoryProvenanceRecord {
        schema_version: EPISTEMIC_SCHEMA_VERSION,
        fact_id: Uuid::nil(),
        epistemic_status: status,
        authority_tier: authority,
        confidence: Some(conf),
        base_confidence: conf,
        confidence_source: match status {
            EpistemicStatus::Explicit => ConfidenceSource::UserExplicit,
            EpistemicStatus::Verified => ConfidenceSource::DocumentDirect,
            EpistemicStatus::Inferred => ConfidenceSource::LlmExtractorSelfReport,
            EpistemicStatus::Hypothetical => ConfidenceSource::DeterministicRule,
            EpistemicStatus::Unknown => ConfidenceSource::LegacyUnrated,
        },
        source_conversation_id: None,
        source_message_id: None,
        source_persona_id: Some(pid),
        source_timestamp: if legacy { None } else { Some(now) },
        source_quote_or_ref: if legacy {
            None
        } else {
            item.get("source")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| Some(text.to_owned()))
        },
        extracted_at: now,
        extraction_method: if legacy {
            ExtractionMethod::LegacyBackfill
        } else if status == EpistemicStatus::Inferred {
            ExtractionMethod::LlmTurnExtraction
        } else {
            ExtractionMethod::DirectUserStatement
        },
        supporting_evidence_ids: Vec::new(),
        legacy_unverified: legacy,
        temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
        summarized_at: None,
        last_decayed_at: None,
        invalidation_reason: None,
    }
}

fn handle_store_prov_fact(session: &BridgeSession, params: &Value) -> Result<Value, String> {
    let pid = resolve_persona_id(session, params)?;
    let text = req_str(params, "text")?;
    let tier = parse_tier(params.get("tier").and_then(Value::as_str));
    let cat = params.get("category").and_then(Value::as_str);
    let src = params.get("source").and_then(Value::as_str);
    let prov = build_prov(pid, params, text);
    let id = session
        .runtime
        .block_on(
            session
                .runtime
                .memory()
                .store_fact_with_provenance(pid, text, tier, cat, src, prov),
        )
        .map_err(|e| format!("store_fact_with_provenance failed: {e}"))?;
    Ok(json!({ "fact_id": id }))
}

fn handle_seed_bulk(session: &BridgeSession, params: &Value) -> Result<Value, String> {
    let pid = resolve_persona_id(session, params)?;
    let raw_items = params
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing array 'items'".to_owned())?;
    let mut batch = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let text = item
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| "seed item missing 'text'".to_owned())?;
        let tier = parse_tier(item.get("tier").and_then(Value::as_str));
        let cat = item
            .get("category")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let src = item
            .get("source")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let prov = build_prov(pid, item, text);
        batch.push((text.to_owned(), tier, cat, src, prov));
    }
    let ids = session
        .runtime
        .block_on(
            session
                .runtime
                .memory()
                .store_facts_batch_with_provenance(pid, batch),
        )
        .map_err(|e| format!("memory_seed_bulk store failed: {e}"))?;
    Ok(json!({ "persona_id": pid, "inserted": ids.len(), "fact_ids": ids }))
}
