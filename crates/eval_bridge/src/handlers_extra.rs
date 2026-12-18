//! Direct CoV and ContextAssembler handlers split from `handlers_cognitive.rs`.
//!
//! 1. Responsibility: Implements `verify_run_direct` and `context_assemble` RPC operations.
//! 2. Why it exists: Keeps every file in `crates/eval_bridge` comfortably below the 500-line ceiling.
//! 3. Architectural boundaries: Evaluation adapter helper calling public `companion-*` APIs only.
//! 4. Dependencies: `companion-{context,core,engine,verify}`, `tokio_util`, `serde_json`.
//! 5. Relationships: Called from `handlers_cognitive.rs`.

use companion_context::{ContextAssembler, ContextBudgetConfig, ContextInputs};
use companion_core::{ConversationId, MessageId, MessageRecord, MessageRole, MessageStatus};
use companion_engine::ChatPromptMessage;
use companion_verify::VerifyTurnRequest;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::handlers_conv::BridgeSession;
use crate::protocol::parse_id_field;

pub(crate) fn resolve_conv_id(
    session: &BridgeSession,
    params: &Value,
) -> Result<ConversationId, String> {
    if params.get("conversation_id").is_some() {
        parse_id_field(params, "conversation_id")
    } else {
        Ok(session
            .runtime
            .persona_manager()
            .active_snapshot()
            .active_conversation)
    }
}

pub(crate) fn handle_verify_direct(
    session: &BridgeSession,
    params: &Value,
) -> Result<Value, String> {
    let cid = resolve_conv_id(session, params)?;
    let prompt_text = params
        .get("user_text")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing 'user_text'".to_owned())?;
    let snap = session.runtime.persona_manager().active_snapshot();
    let mut history = session
        .runtime
        .block_on(session.runtime.repo().list_messages(cid))
        .map_err(|e| format!("list_messages failed: {e}"))?;
    if let Some(pending) = params.get("pending_user_text").and_then(Value::as_str) {
        history.push(MessageRecord {
            id: MessageId::new(),
            conversation_id: cid,
            persona_id: snap.persona.id,
            role: MessageRole::User,
            content: pending.to_owned(),
            reasoning_content: None,
            status: MessageStatus::Completed,
            token_count: None,
            created_at: chrono::Utc::now(),
        });
    }
    let pipeline = companion_verify::VerificationPipeline::new(
        session.runtime.config().verify.clone(),
        session.runtime.client().clone(),
        session.runtime.memory().clone(),
        session.runtime.event_bus().clone(),
    );
    let req = VerifyTurnRequest {
        persona_id: snap.persona.id,
        message_id: MessageId::new(),
        model_id: session.runtime.config().engine.model_id.clone(),
        prompt_messages: vec![
            ChatPromptMessage {
                role: "system".to_owned(),
                content: snap.persona.system_prompt,
            },
            ChatPromptMessage {
                role: "user".to_owned(),
                content: prompt_text.to_owned(),
            },
        ],
        recent_history: history,
        app_data_evidence: params
            .get("app_data_evidence")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
    };
    let outcome = session
        .runtime
        .block_on(pipeline.verify_turn(req, None, CancellationToken::new()))
        .map_err(|e| format!("verify_turn failed: {e}"))?;
    Ok(json!({
        "final_content": outcome.final_content,
        "report": outcome.report,
    }))
}

pub(crate) fn handle_context_assemble(
    session: &BridgeSession,
    params: &Value,
) -> Result<Value, String> {
    let cid = resolve_conv_id(session, params)?;
    let snap = session.runtime.persona_manager().active_snapshot();
    let mut history = session
        .runtime
        .block_on(session.runtime.repo().list_messages(cid))
        .map_err(|e| format!("list_messages failed: {e}"))?;
    if let Some(pending) = params.get("pending_user_text").and_then(Value::as_str) {
        history.push(MessageRecord {
            id: MessageId::new(),
            conversation_id: cid,
            persona_id: snap.persona.id,
            role: MessageRole::User,
            content: pending.to_owned(),
            reasoning_content: None,
            status: MessageStatus::Completed,
            token_count: None,
            created_at: chrono::Utc::now(),
        });
    }
    let query = params
        .get("query")
        .or_else(|| params.get("user_query"))
        .and_then(Value::as_str)
        .or_else(|| history.last().map(|m| m.content.as_str()))
        .unwrap_or("");
    let max_ctx = params
        .get("max_context_tokens")
        .and_then(Value::as_u64)
        .map_or(8192, |v| v as usize);
    let reserve = params
        .get("completion_reserve_tokens")
        .and_then(Value::as_u64)
        .map_or(1024, |v| v as usize);
    let bundle = session
        .runtime
        .block_on(session.runtime.memory().recall_evidence_for_turn(
            snap.persona.id,
            query,
            16,
            true,
        ))
        .unwrap_or_default();
    let cfg = ContextBudgetConfig {
        max_context_tokens: max_ctx,
        completion_reserve_tokens: reserve,
        ..ContextBudgetConfig::default()
    };
    let assembled = ContextAssembler::new(cfg)
        .with_max_context_tokens(max_ctx)
        .assemble(
            &ContextInputs {
                persona_system_prompt: params
                    .get("system_prompt")
                    .or_else(|| params.get("persona_system_prompt"))
                    .and_then(Value::as_str)
                    .unwrap_or(&snap.persona.system_prompt),
                emotion_prose: params
                    .get("emotion_prose")
                    .and_then(Value::as_str)
                    .unwrap_or(&snap.emotion_prose),
                operational_signals: params
                    .get("operational_signals")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
                operational_schedule: params
                    .get("operational_schedule")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
                recalled_facts: &[],
                evidence_bundle: Some(&bundle),
                history: &history,
            },
            session.runtime.memory(),
        );
    Ok(json!({
        "messages": assembled.messages,
        "estimated_tokens": assembled.estimated_tokens,
        "retained_history_turns": assembled.retained_history_turns,
        "total_history_records": history.len(),
        "recalled_fact_count": bundle.current.len(),
    }))
}
