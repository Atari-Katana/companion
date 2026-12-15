//! Post-turn LLM emotional appraisal background worker.
//!
//! 1. Responsibility: Dispatches a lightweight non-streaming Dreadnought appraisal and updates persona emotion state.
//! 2. Why it exists: Captures subtle conversational affect shifts beyond deterministic keyword heuristics without blocking turns.
//! 3. Architectural boundaries: Background Tokio task; never blocks GPUI or fails a completed turn when offline/non-JSON.
//! 4. Dependencies: `tokio`, `tracing`, `companion-{emotion,engine,persona,ui}`.
//! 5. Relationships: Spawned from `crates/app/src/turn_runner.rs` / `agent_runner.rs` after assistant replies complete.

use std::sync::Arc;

use companion_core::MessageRecord;
use companion_core::tuning::{current_tuning, global_telemetry};
use companion_emotion::{build_appraisal_messages, parse_appraisal_json};
use companion_engine::{
    ChatPromptMessage, ChatRequest, DreadnoughtClient, default_chat_stop_sequences,
};
use companion_persona::PersonaManager;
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

/// Records turn completion latency & throughput metrics into global autotuner telemetry.
pub(crate) fn record_turn_telemetry(
    turn_t0: std::time::Instant,
    first_ms: Option<f64>,
    tok_count: Option<u32>,
    succeeded: bool,
    cancelled: bool,
) {
    let total_ms = turn_t0.elapsed().as_secs_f64() * 1000.0;
    let decode_tps = first_ms.and_then(|ttft| {
        let secs = ((total_ms - ttft) / 1000.0).max(1e-4);
        tok_count.map(|t| f64::from(t.saturating_sub(1).max(1)) / secs)
    });
    global_telemetry().record_turn(succeeded, cancelled, first_ms, decode_tps, None);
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
