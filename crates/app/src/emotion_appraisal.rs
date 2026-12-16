//! Post-turn LLM emotional appraisal background worker.
//!
//! 1. Responsibility: Dispatches a lightweight non-streaming Dreadnought appraisal and updates persona emotion state.
//! 2. Why it exists: Captures subtle conversational affect shifts beyond deterministic keyword heuristics without blocking turns.
//! 3. Architectural boundaries: Background Tokio task; never blocks GPUI or fails a completed turn when offline/non-JSON.
//! 4. Dependencies: `tokio`, `tracing`, `companion-{emotion,engine,persona,ui}`.
//! 5. Relationships: Spawned from `crates/app/src/turn_runner.rs` / `agent_runner.rs` after assistant replies complete.

use std::sync::Arc;

use companion_core::tuning::{TuningConfig, current_tuning, global_telemetry};
use companion_core::{ConversationId, MessageId, MessageRecord, MessageStatus, TurnId};
use companion_emotion::{build_appraisal_messages, parse_appraisal_json};
use companion_engine::{
    ChatPromptMessage, ChatRequest, DreadnoughtClient, EngineError, default_chat_stop_sequences,
};
use companion_persona::PersonaManager;
use companion_storage::ChatRepository;
use companion_ui::UiEvent;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Runs a foreground-preemptible post-turn LLM appraisal updating the active persona's PAD state.
pub(crate) async fn run_llm_emotion_appraisal(
    client: DreadnoughtClient,
    model_id: Option<String>,
    persona_mgr: Arc<PersonaManager>,
    event_tx: mpsc::Sender<UiEvent>,
    user_text: String,
    assistant_text: String,
    cancel: CancellationToken,
) {
    let em_cfg = current_tuning().emotion.clone();
    let total_chars = user_text.trim().len() + assistant_text.trim().len();
    if cancel.is_cancelled()
        || !em_cfg.appraisal_enabled
        || total_chars < em_cfg.appraisal_min_chars as usize
        || total_chars == 0
    {
        return;
    }

    let messages = build_appraisal_messages(&user_text, &assistant_text)
        .into_iter()
        .map(|(role, content)| ChatPromptMessage { role, content })
        .collect();
    let req = ChatRequest {
        model: model_id,
        temperature: Some(em_cfg.appraisal_temperature as f32),
        max_completion_tokens: Some(u32::try_from(em_cfg.appraisal_max_tokens).unwrap_or(64)),
        stop: default_chat_stop_sequences(),
        ..ChatRequest::new(messages)
    };

    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => return,
        res = client.chat_complete(req) => res,
    };

    match result {
        Ok(resp) => {
            if let Some(res) = parse_appraisal_json(&resp.content) {
                global_telemetry().record_emotion_appraisal(true);
                let (_report, view) = persona_mgr.apply_external_appraisal(
                    res.delta,
                    res.direction,
                    res.has_memory_cue,
                );
                let _ = event_tx.send(UiEvent::EmotionStateUpdated(view)).await;
            } else {
                global_telemetry().record_emotion_appraisal(false);
                tracing::debug!(
                    raw_len = resp.content.len(),
                    "Post-turn LLM emotion appraisal returned non-JSON; skipping"
                );
            }
        }
        Err(err) => {
            global_telemetry().record_emotion_appraisal(false);
            tracing::debug!(%err, "Post-turn LLM emotion appraisal failed; skipping");
        }
    }
}

/// Detects token degeneration (`>= 6` `\u{FFFD}` UTF-8 corruption chars or repeated 3-word n-gram loops).
pub(crate) fn is_degenerated_response(text: &str) -> bool {
    if text.chars().filter(|&c| c == '\u{FFFD}').count() >= 6 {
        return true;
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() < 15 {
        return false;
    }
    let mut counts: std::collections::HashMap<(&str, &str, &str), usize> =
        std::collections::HashMap::new();
    for win in words.windows(3) {
        let entry = counts.entry((win[0], win[1], win[2])).or_insert(0);
        *entry += 1;
        if *entry >= 5 {
            return true;
        }
    }
    false
}

/// Recovers a concise visible reply on the GPU fast-path when `<think>` exhausted completion tokens.
pub(crate) async fn recover_empty_content_from_reasoning(
    client: &DreadnoughtClient,
    original: &ChatRequest,
    reasoning: &str,
    cancel: &CancellationToken,
) -> Option<(String, u32)> {
    let last_user = original
        .messages
        .iter()
        .rfind(|m| m.role == "user")
        .map_or("Answer concisely.", |m| m.content.as_str());
    let trimmed_r = reasoning.trim();
    let tail_start = trimmed_r
        .char_indices()
        .rev()
        .nth(1199)
        .map_or(0, |(idx, _)| idx);
    let tail = &trimmed_r[tail_start..];
    let messages = vec![
        ChatPromptMessage {
            role: "system".to_owned(),
            content: "You convert draft notes into a concise final answer for the user. Respond directly in 1-5 sentences.".to_owned(),
        },
        ChatPromptMessage {
            role: "user".to_owned(),
            content: format!(
                "User request: {last_user}\n\nDraft notes:\n{tail}\n\nWrite the concise final answer now."
            ),
        },
    ];
    let req = ChatRequest {
        model: original.model.clone(),
        max_completion_tokens: Some(1024),
        temperature: Some(0.2),
        top_p: Some(0.9),
        presence_penalty: Some(0.0),
        frequency_penalty: Some(0.0),
        stop: default_chat_stop_sequences(),
        response_format: None,
        ..ChatRequest::new(messages)
    };
    let res = tokio::select! {
        biased;
        _ = cancel.cancelled() => return None,
        res = client.chat_complete(req) => res,
    };
    match res {
        Ok(resp) => {
            let cleaned = resp.content.trim_start_matches('\n').to_owned();
            (!cleaned.trim().is_empty()).then_some((cleaned, resp.completion_tokens))
        }
        Err(err) => {
            tracing::debug!(%err, "Empty-content reasoning recovery failed");
            None
        }
    }
}

/// Records turn completion latency, throughput, and response coherence into global autotuner telemetry.
pub(crate) fn record_turn_telemetry(
    turn_t0: std::time::Instant,
    first_ms: Option<f64>,
    tok_count: Option<u32>,
    succeeded: bool,
    cancelled: bool,
    content: &str,
) {
    let total_ms = turn_t0.elapsed().as_secs_f64() * 1000.0;
    let decode_tps = first_ms.and_then(|ttft| {
        let secs = ((total_ms - ttft) / 1000.0).max(1e-4);
        tok_count.map(|t| f64::from(t.saturating_sub(1).max(1)) / secs)
    });
    let tel = global_telemetry();
    tel.record_turn(succeeded, cancelled, first_ms, decode_tps, None);
    if succeeded {
        tel.record_response_quality(is_degenerated_response(content));
    }
}

/// Handles an initial `chat_stream` failure by updating SQLite state and notifying the UI.
pub(crate) async fn handle_stream_open_err(
    repo: &ChatRepository,
    event_tx: &mpsc::Sender<UiEvent>,
    message_id: MessageId,
    conversation_id: ConversationId,
    turn_id: TurnId,
    err: EngineError,
) {
    let status = if matches!(err, EngineError::Cancelled) {
        MessageStatus::Cancelled
    } else {
        MessageStatus::Error
    };
    let _ = repo
        .update_message_completion(message_id, conversation_id, "", None, status, None)
        .await;
    let ev = if status == MessageStatus::Cancelled {
        UiEvent::StreamCancelled {
            conversation_id,
            message_id,
            turn_id,
            final_content: String::new(),
            final_reasoning: None,
        }
    } else {
        UiEvent::StreamError {
            conversation_id: Some(conversation_id),
            message_id: Some(message_id),
            turn_id: Some(turn_id),
            final_content: Some(String::new()),
            final_reasoning: None,
            error: err.to_string(),
        }
    };
    let _ = event_tx.send(ev).await;
}

/// Recovers empty content via JSON-constrained completion when `<think>` consumed the budget, or fails.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn recover_or_fail_empty_content(
    client: &DreadnoughtClient,
    original: &ChatRequest,
    reasoning: &str,
    cancel: &CancellationToken,
    event_tx: &mpsc::Sender<UiEvent>,
    conversation_id: ConversationId,
    message_id: MessageId,
    turn_id: TurnId,
    content: &mut String,
    tok_count: &mut Option<u32>,
    final_status: &mut MessageStatus,
    error_msg: &mut Option<String>,
) {
    if let Some((rec, extra)) =
        recover_empty_content_from_reasoning(client, original, reasoning, cancel).await
    {
        *content = rec.clone();
        *tok_count = Some(tok_count.unwrap_or(0).saturating_add(extra));
        let _ = event_tx
            .send(UiEvent::StreamContentDelta {
                conversation_id,
                message_id,
                turn_id,
                delta: rec,
            })
            .await;
    } else {
        *final_status = MessageStatus::Error;
        *error_msg = Some(
            "Model exhausted its token budget inside internal reasoning without producing a visible reply."
                .to_owned(),
        );
    }
}

/// Builds a bounded streaming [`ChatRequest`].
pub(crate) fn build_streaming_chat_request(
    messages: Vec<ChatPromptMessage>,
    model: Option<String>,
    eff_max: usize,
    prompt_tokens: usize,
    tuning: &TuningConfig,
) -> ChatRequest {
    let avail = eff_max.saturating_sub(prompt_tokens.saturating_add(64));
    let safe_max_tok = (tuning.engine.chat_max_completion_tokens as usize)
        .min(avail.max(128))
        .clamp(64, 2048) as u32;
    ChatRequest {
        model,
        max_completion_tokens: Some(safe_max_tok),
        temperature: Some(tuning.engine.chat_temperature as f32),
        top_p: Some(tuning.engine.chat_top_p as f32),
        presence_penalty: Some(tuning.engine.chat_presence_penalty as f32),
        frequency_penalty: Some(tuning.engine.chat_frequency_penalty as f32),
        stop: default_chat_stop_sequences(),
        ..ChatRequest::new(messages)
    }
}

/// Emits a `UiEvent::StreamError` without blocking.
pub(crate) async fn emit_stream_err(
    tx: &mpsc::Sender<UiEvent>,
    cid: Option<ConversationId>,
    id: Option<MessageId>,
    turn_id: Option<TurnId>,
    error: String,
) {
    let _ = tx
        .send(UiEvent::StreamError {
            conversation_id: cid,
            message_id: id,
            turn_id,
            final_content: None,
            final_reasoning: None,
            error,
        })
        .await;
}

pub(crate) fn extract_system_preamble(messages: &[ChatPromptMessage]) -> String {
    messages
        .iter()
        .filter(|m| m.role == "system")
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(crate) fn prior_turns(history: &[MessageRecord]) -> Vec<MessageRecord> {
    history
        .split_last()
        .map_or_else(Vec::new, |(_, prior)| prior.to_vec())
}
