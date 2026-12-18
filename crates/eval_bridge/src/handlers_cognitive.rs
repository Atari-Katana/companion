//! Memory, Chain of Verification, Persona/Emotion, and Context subsystem RPC handlers.
//!
//! 1. Responsibility: Exposes direct production Engram, CoV, Emotion, Persona, and Context calls to Python.
//! 2. Why it exists: Allows component-level inspection without duplicating Rust logic in Python.
//! 3. Architectural boundaries: Bridge RPC adapter calling public `companion-*` APIs only.
//! 4. Dependencies: `atrium-emotion`, `companion-{context,core,emotion,engine,memory,persona,verify}`, `jamjet-engram`.
//! 5. Relationships: Dispatched from `main.rs`; paired with `handlers_conv.rs`.

use companion_context::PersistenceClassifier;
use companion_core::{PersonaId, VerificationReport, VoiceMetadata};
use companion_emotion::{EmotionDirection, EmotionState, mapper::map_text_to_affect};
use companion_persona::PersonaCreateParams;
use engram::{FactId, MemoryTier};
use serde_json::{Value, json};

use crate::handlers_conv::BridgeSession;
use crate::handlers_extra::{handle_context_assemble, handle_verify_direct, resolve_conv_id};
use crate::protocol::parse_id_field;

pub(crate) fn handle_cognitive_op(
    session: &BridgeSession,
    op: &str,
    params: &Value,
) -> Result<Option<Value>, String> {
    let val = match op {
        "memory_embedder_backend" => json!({
            "backend": session.runtime.memory().embedder_backend(),
        }),
        "memory_list_facts" => {
            let pid = resolve_persona_id(session, params)?;
            let facts = session
                .runtime
                .block_on(session.runtime.memory().list_persona_facts(pid))
                .map_err(|e| format!("list_persona_facts failed: {e}"))?;
            json!({ "persona_id": pid, "facts": facts })
        }
        "memory_recall" => {
            let pid = resolve_persona_id(session, params)?;
            let query = params
                .get("query")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing string parameter 'query'".to_owned())?;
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
                        .recall_for_turn(pid, query, max_results),
                )
                .map_err(|e| format!("recall_for_turn failed: {e}"))?;
            json!({ "persona_id": pid, "facts": facts })
        }
        "memory_store_fact" => {
            let pid = resolve_persona_id(session, params)?;
            let text = params
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing string parameter 'text'".to_owned())?;
            let tier = match params.get("tier").and_then(Value::as_str) {
                Some("working") => MemoryTier::Working,
                Some("knowledge") => MemoryTier::Knowledge,
                _ => MemoryTier::Conversation,
            };
            let cat = params.get("category").and_then(Value::as_str);
            let src = params.get("source").and_then(Value::as_str);
            let id = session
                .runtime
                .block_on(
                    session
                        .runtime
                        .memory()
                        .store_fact(pid, text, tier, cat, src),
                )
                .map_err(|e| format!("store_fact failed: {e}"))?;
            json!({ "fact_id": id })
        }
        "memory_extract_turn" => {
            let pid = resolve_persona_id(session, params)?;
            let user_text = params
                .get("user_text")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing 'user_text'".to_owned())?;
            let assistant_text = params
                .get("assistant_text")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing 'assistant_text'".to_owned())?;
            let model_id = params
                .get("model_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| session.runtime.config().engine.model_id.clone());
            let ids = session
                .runtime
                .block_on(session.runtime.memory().extract_turn_facts(
                    pid,
                    user_text,
                    assistant_text,
                    session.runtime.client(),
                    model_id,
                ))
                .map_err(|e| format!("extract_turn_facts failed: {e}"))?;
            json!({ "fact_ids": ids })
        }
        "memory_consolidate" => {
            let pid = resolve_persona_id(session, params)?;
            let res = session
                .runtime
                .block_on(session.runtime.memory().consolidate_persona(pid, None))
                .map_err(|e| format!("consolidate_persona failed: {e}"))?;
            json!({
                "facts_decayed": res.facts_decayed,
                "facts_promoted": res.facts_promoted,
                "facts_deduped": res.facts_deduped,
                "facts_summarized": res.facts_summarized,
            })
        }
        "memory_rollback_facts" => {
            let raw_ids = params
                .get("fact_ids")
                .and_then(Value::as_array)
                .ok_or_else(|| "missing array 'fact_ids'".to_owned())?;
            let mut ids = Vec::with_capacity(raw_ids.len());
            for item in raw_ids {
                let id: FactId = serde_json::from_value(item.clone())
                    .map_err(|e| format!("invalid fact_id '{item}': {e}"))?;
                ids.push(id);
            }
            let removed = session
                .runtime
                .block_on(session.runtime.memory().rollback_fact_ids(&ids))
                .map_err(|e| format!("rollback_fact_ids failed: {e}"))?;
            json!({ "removed": removed })
        }
        "memory_delete_persona" => {
            let pid: PersonaId = parse_id_field(params, "persona_id")?;
            let deleted = session
                .runtime
                .block_on(session.runtime.memory().delete_persona_memory(pid))
                .map_err(|e| format!("delete_persona_memory failed: {e}"))?;
            json!({ "deleted": deleted })
        }
        "verify_list_reports" => {
            let cid = resolve_conv_id(session, params)?;
            let vr = session.runtime.verify_repo();
            let reports: Vec<VerificationReport> = session
                .runtime
                .block_on(vr.list_reports_for_conversation(cid))
                .map_err(|e| format!("list_reports_for_conversation failed: {e}"))?;
            json!({ "conversation_id": cid, "reports": reports })
        }
        "verify_run_direct" => handle_verify_direct(session, params)?,
        "persona_snapshot" => {
            let snap = session.runtime.persona_manager().active_snapshot();
            let (pid, epoch) = session.runtime.persona_manager().active_affect_epoch();
            json!({
                "persona": snap.persona,
                "active_conversation": snap.active_conversation,
                "conversations": snap.conversations,
                "messages": snap.messages,
                "emotion_prose": snap.emotion_prose,
                "emotion_inspector": snap.emotion_inspector,
                "affect_epoch_persona": pid,
                "affect_epoch": epoch,
            })
        }
        "persona_list" => {
            let list = session
                .runtime
                .block_on(session.runtime.persona_manager().list_personas())
                .map_err(|e| format!("list_personas failed: {e}"))?;
            json!({ "personas": list })
        }
        "persona_create" => handle_persona_create(session, params)?,
        "persona_switch" => {
            let pid: PersonaId = parse_id_field(params, "persona_id")?;
            let snap = session
                .runtime
                .block_on(session.runtime.persona_manager().switch_persona(pid))
                .map_err(|e| format!("switch_persona failed: {e}"))?;
            json!({
                "persona": snap.persona,
                "active_conversation": snap.active_conversation,
                "emotion_inspector": snap.emotion_inspector,
                "conversations": snap.conversations,
            })
        }
        "persona_delete" => {
            let pid: PersonaId = parse_id_field(params, "persona_id")?;
            let snap = session
                .runtime
                .block_on(session.runtime.persona_manager().delete_persona(pid))
                .map_err(|e| format!("delete_persona failed: {e}"))?;
            json!({ "active_persona": snap.persona })
        }
        "emotion_apply_text" => {
            let pid = resolve_persona_id(session, params)?;
            let text = params
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing 'text'".to_owned())?;
            let out = session
                .runtime
                .persona_manager()
                .apply_user_affect_for_persona(pid, text)
                .ok_or_else(|| format!("persona {pid} is not active"))?;
            json!({
                "affect_epoch": out.0,
                "dominant_emotion": out.1.dominant_emotion,
                "delta_magnitude": out.1.delta_magnitude,
                "inspector": out.2,
            })
        }
        "emotion_apply_external" => {
            let pid = resolve_persona_id(session, params)?;
            let expected_epoch = params
                .get("expected_epoch")
                .and_then(Value::as_u64)
                .ok_or_else(|| "missing 'expected_epoch'".to_owned())?;
            let pad = parse_pad(params.get("delta"))?;
            let dir = match params.get("direction").and_then(Value::as_str) {
                Some("self_directed") => EmotionDirection::SelfDirected,
                Some("user_directed") => EmotionDirection::UserDirected,
                Some("memory_directed") => EmotionDirection::MemoryDirected,
                _ => EmotionDirection::Neutral,
            };
            let has_cue = params
                .get("has_memory_cue")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let res = session
                .runtime
                .persona_manager()
                .apply_external_appraisal_for_persona(
                    pid,
                    expected_epoch,
                    EmotionState::new(pad[0], pad[1], pad[2]),
                    dir,
                    has_cue,
                );
            match res {
                Some((rep, view)) => json!({
                    "applied": true,
                    "dominant_emotion": rep.dominant_emotion,
                    "delta_magnitude": rep.delta_magnitude,
                    "inspector": view,
                }),
                None => json!({ "applied": false }),
            }
        }
        "emotion_tick" => {
            let steps = params.get("steps").and_then(Value::as_u64).unwrap_or(1);
            let mut last = session.runtime.persona_manager().tick_active_emotion();
            for _ in 1..steps.min(500) {
                last = session.runtime.persona_manager().tick_active_emotion();
            }
            json!({ "inspector": last })
        }
        "emotion_flush" => {
            let wrote = session
                .runtime
                .block_on(
                    session
                        .runtime
                        .persona_manager()
                        .flush_active_emotion_if_dirty(),
                )
                .map_err(|e| format!("flush_active_emotion_if_dirty failed: {e}"))?;
            json!({ "wrote": wrote })
        }
        "emotion_map_text" => {
            let text = params
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing 'text'".to_owned())?;
            let mapped = map_text_to_affect(text);
            json!({
                "delta": [mapped.delta.pleasure, mapped.delta.arousal, mapped.delta.dominance],
                "has_memory_cue": mapped.has_memory_cue,
            })
        }
        "context_classify" => {
            let text = params
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing 'text'".to_owned())?;
            let dec = PersistenceClassifier.classify(text);
            json!({
                "category": dec.category,
                "target": dec.target,
                "confidence": dec.confidence,
                "uncertain": dec.uncertain,
                "should_extract_to_engram": dec.category.should_extract_to_engram(),
                "rationale": dec.rationale,
            })
        }
        "context_assemble" => handle_context_assemble(session, params)?,
        _ => return Ok(None),
    };
    Ok(Some(val))
}

pub(crate) fn resolve_persona_id(
    session: &BridgeSession,
    params: &Value,
) -> Result<PersonaId, String> {
    if params.get("persona_id").is_some() {
        parse_id_field(params, "persona_id")
    } else {
        Ok(session
            .runtime
            .persona_manager()
            .active_snapshot()
            .persona
            .id)
    }
}

fn parse_pad(val: Option<&Value>) -> Result<[f32; 3], String> {
    let Some(v) = val else {
        return Ok([0.0, 0.0, 0.0]);
    };
    let arr = v
        .as_array()
        .filter(|a| a.len() == 3)
        .ok_or_else(|| "PAD vector must be a 3-element float array".to_owned())?;
    Ok([
        arr[0].as_f64().unwrap_or(0.0) as f32,
        arr[1].as_f64().unwrap_or(0.0) as f32,
        arr[2].as_f64().unwrap_or(0.0) as f32,
    ])
}

fn handle_persona_create(session: &BridgeSession, params: &Value) -> Result<Value, String> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing 'name'".to_owned())?
        .to_owned();
    let system_prompt = params
        .get("system_prompt")
        .and_then(Value::as_str)
        .unwrap_or("You are a helpful assistant.")
        .to_owned();
    let decay_rate = params
        .get("decay_rate")
        .and_then(Value::as_f64)
        .unwrap_or(0.05) as f32;
    let baseline_pad = parse_pad(params.get("baseline_pad"))?;
    let pm = session.runtime.persona_manager();
    let rec = session
        .runtime
        .block_on(pm.create_persona(PersonaCreateParams {
            name,
            system_prompt,
            portrait_path: None,
            voice_config: VoiceMetadata::default(),
            baseline_pad,
            decay_rate,
        }))
        .map_err(|e| format!("create_persona failed: {e}"))?;
    Ok(json!({ "persona": rec }))
}
