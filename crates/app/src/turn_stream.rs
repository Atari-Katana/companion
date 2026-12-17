//! Standard SSE streaming turn execution and `<think>` budget-exhaustion recovery.
//!
//! 1. Responsibility: Opens timed SSE streams, forwards delta tokens to UI, calibrates token ratio, and finalizes turns.
//! 2. Why it exists: Keeps `turn_runner.rs` modular (<= 500 lines) alongside `agent_runner.rs` and `verify_runner.rs`.
//! 3. Architectural boundaries: Background Tokio lane worker; never blocks GPUI threads.
//! 4. Dependencies: `tokio`, `companion-{core,engine}`, `turn_lifecycle`, `emotion_appraisal`.
//! 5. Relationships: Dispatched from `turn_runner::execute_turn_in_lane` for `TurnMode::Standard`.

use std::sync::Arc;

use companion_engine::{ChatRequest, EngineError, StreamEvent, StreamTimingSink};

use crate::commands::CommandContext;
use crate::emotion_appraisal::recover_empty_content_from_reasoning;
use crate::turn_lifecycle::{PostTurnRequest, TurnFinalizer, TurnOutcome, TurnTerminalStatus};

/// Runs a standard streaming Dreadnought turn and finalizes DB + lifecycle instrumentation.
pub(crate) async fn run_streaming_turn(
    ctx: &CommandContext,
    prompt_chars: usize,
    req: ChatRequest,
    mut finalizer: TurnFinalizer,
    timing: Arc<StreamTimingSink>,
) -> Option<PostTurnRequest> {
    let cancel = finalizer.cancel.clone();
    let shutdown = finalizer.shutdown.clone();
    let recovery_model = req.model.clone();
    let recovery_user_prompt = req
        .messages
        .iter()
        .rfind(|m| m.role == "user")
        .map(|m| m.content.clone());

    let open_res = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(EngineError::Cancelled),
        _ = shutdown.cancelled() => Err(EngineError::Cancelled),
        res = ctx.client.chat_stream_with_timing(req, cancel.clone(), Some(timing)) => res,
    };
    let mut rx = match open_res {
        Ok(rx) => rx,
        Err(err) => {
            let status = if matches!(err, EngineError::Cancelled)
                || cancel.is_cancelled()
                || shutdown.is_cancelled()
            {
                TurnTerminalStatus::Cancelled
            } else {
                TurnTerminalStatus::Failed(err.to_string())
            };
            return finalizer
                .finalize(TurnOutcome {
                    content: String::new(),
                    reasoning: None,
                    token_count: None,
                    status,
                })
                .await;
        }
    };

    let (mut content, mut reasoning) = (String::with_capacity(512), String::with_capacity(256));
    let mut tok_count: Option<u32> = None;
    let mut explicit_status: Option<TurnTerminalStatus> = None;

    loop {
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                explicit_status = Some(TurnTerminalStatus::Cancelled);
                break;
            }
            _ = shutdown.cancelled() => {
                explicit_status = Some(TurnTerminalStatus::Cancelled);
                break;
            }
            item = rx.recv() => item,
        };
        let Some(item) = next else {
            break;
        };
        match item {
            Ok(StreamEvent::ContentDelta(delta)) => {
                let clean = if content.is_empty() {
                    delta.trim_start_matches('\n').to_owned()
                } else {
                    delta
                };
                if clean.is_empty() {
                    continue;
                }
                content.push_str(&clean);
                let _ = finalizer.emit_content_delta(clean).await;
            }
            Ok(StreamEvent::ReasoningDelta(delta)) => {
                reasoning.push_str(&delta);
                let _ = finalizer.emit_reasoning_delta(delta).await;
            }
            Ok(StreamEvent::Usage {
                prompt_tokens,
                completion_tokens,
            }) => {
                ctx.token_counter
                    .record_observed_ratio(prompt_chars, prompt_tokens as usize);
                finalizer.set_prompt_tokens(prompt_tokens);
                tok_count = Some(completion_tokens);
            }
            Ok(StreamEvent::Finished { .. }) => {
                explicit_status = Some(TurnTerminalStatus::Completed);
                break;
            }
            Ok(StreamEvent::Cancelled) => {
                explicit_status = Some(TurnTerminalStatus::Cancelled);
                break;
            }
            Err(err) => {
                explicit_status = Some(TurnTerminalStatus::Failed(err.to_string()));
                break;
            }
        }
    }

    let mut status = match explicit_status {
        Some(s) => s,
        None => {
            if cancel.is_cancelled() || shutdown.is_cancelled() {
                TurnTerminalStatus::Cancelled
            } else {
                TurnTerminalStatus::Failed("stream closed unexpectedly".to_owned())
            }
        }
    };

    if matches!(status, TurnTerminalStatus::Completed)
        && content.trim().is_empty()
        && !reasoning.trim().is_empty()
        && !cancel.is_cancelled()
        && !shutdown.is_cancelled()
    {
        if let Some((rec, extra)) = recover_empty_content_from_reasoning(
            &ctx.client,
            recovery_model,
            recovery_user_prompt
                .as_deref()
                .unwrap_or("Answer concisely."),
            &reasoning,
            &cancel,
        )
        .await
        {
            content = rec.clone();
            tok_count = Some(tok_count.unwrap_or(0).saturating_add(extra));
            let _ = finalizer.emit_content_delta(rec).await;
        } else if cancel.is_cancelled() || shutdown.is_cancelled() {
            status = TurnTerminalStatus::Cancelled;
        } else {
            status = TurnTerminalStatus::Failed(
                "Model exhausted its token budget inside internal reasoning without producing a visible reply."
                    .to_owned(),
            );
        }
    }

    finalizer
        .finalize(TurnOutcome {
            content,
            reasoning: (!reasoning.trim().is_empty()).then_some(reasoning),
            token_count: tok_count,
            status,
        })
        .await
}
