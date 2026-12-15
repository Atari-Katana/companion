//! Post-turn LLM emotional appraisal background worker.
//!
//! 1. Responsibility: Dispatches a lightweight non-streaming Dreadnought appraisal and updates persona emotion state.
//! 2. Why it exists: Captures subtle conversational affect shifts beyond deterministic keyword heuristics without blocking turns.
//! 3. Architectural boundaries: Background Tokio task; never blocks GPUI or fails a completed turn when offline/non-JSON.
//! 4. Dependencies: `tokio`, `tracing`, `companion-{emotion,engine,persona,ui}`.
//! 5. Relationships: Spawned from `crates/app/src/turn_runner.rs` / `agent_runner.rs` after assistant replies complete.

use std::sync::Arc;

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
    if cancel.is_cancelled() || (user_text.trim().is_empty() && assistant_text.trim().is_empty()) {
        return;
    }

    let messages = build_appraisal_messages(&user_text, &assistant_text)
        .into_iter()
        .map(|(role, content)| ChatPromptMessage { role, content })
        .collect();
    let req = ChatRequest {
        model: model_id,
        temperature: Some(0.0),
        max_completion_tokens: Some(64),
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
                let (_report, view) = persona_mgr.apply_external_appraisal(
                    res.delta,
                    res.direction,
                    res.has_memory_cue,
                );
                let _ = event_tx.send(UiEvent::EmotionStateUpdated(view)).await;
            } else {
                tracing::debug!(
                    raw_len = resp.content.len(),
                    "Post-turn LLM emotion appraisal returned non-JSON; skipping"
                );
            }
        }
        Err(err) => {
            tracing::debug!(%err, "Post-turn LLM emotion appraisal failed; skipping");
        }
    }
}
