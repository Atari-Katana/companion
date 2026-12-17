//! Lane-serialized conversational turn executor, context packing, and streaming runner.
//!
//! 1. Responsibility: Persists user/assistant placeholders, packs budgeted prompts, and drives streaming/agent/CoV turns.
//! 2. Why it exists: Separates turn execution cleanly from coordinator queuing and command routing.
//! 3. Architectural boundaries: Background Tokio lane worker; never touches GPUI threads.
//! 4. Dependencies: `tokio`, `chrono`, `tracing`, `companion-{context,core,engine,ui}`.
//! 5. Relationships: Invoked sequentially per conversation from `crates/app/src/turn_coordinator.rs`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use chrono::Utc;
use companion_context::{
    ContextAssembler, ContextBudgetConfig, ContextInputs, build_prior_history_messages,
};
use companion_core::tuning::{current_tuning, global_telemetry};
use companion_core::{MessageId, MessageRecord, MessageRole, MessageStatus};
use companion_engine::{ChatRequest, EngineError, StreamEvent};
use companion_ui::UiEvent;

use crate::agent_runner::{AgentTurnArgs, run_agent_turn, spawn_post_turn_pipeline};
use crate::commands::CommandContext;
use crate::emotion_appraisal::{
    build_streaming_chat_request, extract_system_preamble, recover_empty_content_from_reasoning,
};
use crate::settings_store::maybe_auto_rename_conversation;
use crate::turn_coordinator::QueuedTurn;
use crate::turn_lifecycle::{
    PostTurnRequest, TurnFinalizer, TurnMode, TurnOutcome, TurnTerminalStatus, send_terminal_ui,
};
use crate::verify_runner::{VerifiedAgentContext, VerifyTurnArgs, run_verified_turn};

/// Executes a single queued conversational turn sequentially inside its conversation lane.
pub(crate) async fn execute_turn_in_lane(queued: QueuedTurn, ctx: &CommandContext) {
    if queued.cancel.is_cancelled() || ctx.shutdown.is_cancelled() {
        return;
    }

    let conversation_id = queued.conversation_id;
    let persona_id = queued.persona_id;
    let turn_id = queued.turn_id;
    let text = queued.text;

    let user_msg = MessageRecord {
        id: MessageId::new(),
        conversation_id,
        persona_id,
        role: MessageRole::User,
        content: text.clone(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    };
    if let Err(err) = ctx.repo.insert_message(&user_msg).await {
        let err_str = err.to_string();
        if !ctx.shutdown.is_cancelled() && !err_str.contains("not found") {
            send_terminal_ui(
                &ctx.event_tx,
                UiEvent::StreamError {
                    conversation_id: Some(conversation_id),
                    message_id: None,
                    turn_id: Some(turn_id),
                    final_content: None,
                    final_reasoning: None,
                    error: format!("failed to persist message: {err_str}"),
                },
                &ctx.shutdown,
            )
            .await;
        }
        return;
    }
    send_terminal_ui(
        &ctx.event_tx,
        UiEvent::MessageAdded(user_msg),
        &ctx.shutdown,
    )
    .await;

    let affect_opt = ctx
        .persona_mgr
        .apply_user_affect_for_persona(persona_id, &text);
    maybe_auto_rename_conversation(conversation_id, persona_id, &text, ctx).await;

    if queued.superseded || queued.cancel.is_cancelled() || ctx.shutdown.is_cancelled() {
        if let Some((_, _, emotion_view)) = affect_opt {
            send_terminal_ui(
                &ctx.event_tx,
                UiEvent::EmotionStateUpdated(emotion_view),
                &ctx.shutdown,
            )
            .await;
        }
        return;
    }

    let Some((affect_epoch, _delta, emotion_view)) = affect_opt else {
        tracing::debug!(%persona_id, %conversation_id, "Dropping turn for non-active persona");
        return;
    };
    send_terminal_ui(
        &ctx.event_tx,
        UiEvent::EmotionStateUpdated(emotion_view.clone()),
        &ctx.shutdown,
    )
    .await;

    let tuning = current_tuning();
    let recall_cap = (tuning.memory.recall_max_results as usize).clamp(1, 32);
    let (history_res, recall_res, schedule_res, signals_res) = tokio::join!(
        ctx.repo.list_messages(conversation_id),
        ctx.memory.recall_for_turn(persona_id, &text, recall_cap),
        ctx.calendar.format_upcoming_schedule(
            Utc::now(),
            tuning.operations.calendar_lookahead_hours as i64,
        ),
        ctx.signals.format_context_block(
            persona_id,
            tuning.operations.signals_context_token_budget as usize,
        ),
    );
    let history = match history_res {
        Ok(msgs) => msgs,
        Err(err) => {
            send_terminal_ui(
                &ctx.event_tx,
                UiEvent::StreamError {
                    conversation_id: Some(conversation_id),
                    message_id: None,
                    turn_id: Some(turn_id),
                    final_content: None,
                    final_reasoning: None,
                    error: format!("failed to load conversation history: {err}"),
                },
                &ctx.shutdown,
            )
            .await;
            return;
        }
    };

    let system_prompt = ctx.persona_mgr.active_system_prompt();
    let initial_class = ctx.classifier.classify(&text);
    let recalled_facts = match recall_res {
        Ok(facts) => facts,
        Err(err) => {
            tracing::warn!(%err, %persona_id, "Engram recall failed; continuing without memory block");
            Vec::new()
        }
    };
    let schedule_block = schedule_res.unwrap_or_default();
    let signals_block = signals_res.unwrap_or_default();

    let eff_max = ctx.effective_max_context.load(Ordering::Relaxed);
    let budget_cfg = ContextBudgetConfig {
        max_context_tokens: eff_max,
        completion_reserve_tokens: tuning.context.completion_reserve_tokens as usize,
        operational_pct: tuning.context.operational_pct as usize,
        memory_pct: tuning.context.memory_pct as usize,
    };
    let assembled = ContextAssembler::new(budget_cfg)
        .with_max_context_tokens(eff_max)
        .assemble_with_estimator(
            &ContextInputs {
                persona_system_prompt: &system_prompt,
                emotion_prose: &emotion_view.prompt_prose,
                operational_signals: &signals_block,
                operational_schedule: &schedule_block,
                recalled_facts: &recalled_facts,
                history: &history,
            },
            &ctx.memory,
            &ctx.token_counter,
        );
    global_telemetry().record_context(history.len(), assembled.retained_history_turns);
    let prompt_chars: usize = assembled.messages.iter().map(|m| m.content.len()).sum();

    if queued.cancel.is_cancelled() || ctx.shutdown.is_cancelled() {
        return;
    }

    let asst_id = MessageId::new();
    let asst_msg = MessageRecord {
        id: asst_id,
        conversation_id,
        persona_id,
        role: MessageRole::Assistant,
        content: String::new(),
        reasoning_content: None,
        status: MessageStatus::Streaming,
        token_count: None,
        created_at: Utc::now(),
    };
    if let Err(err) = ctx.repo.insert_message(&asst_msg).await {
        let err_str = err.to_string();
        if !ctx.shutdown.is_cancelled() && !err_str.contains("not found") {
            send_terminal_ui(
                &ctx.event_tx,
                UiEvent::StreamError {
                    conversation_id: Some(conversation_id),
                    message_id: None,
                    turn_id: Some(turn_id),
                    final_content: None,
                    final_reasoning: None,
                    error: format!("failed to initialize assistant message: {err_str}"),
                },
                &ctx.shutdown,
            )
            .await;
        }
        return;
    }
    send_terminal_ui(
        &ctx.event_tx,
        UiEvent::MessageAdded(asst_msg),
        &ctx.shutdown,
    )
    .await;
    send_terminal_ui(
        &ctx.event_tx,
        UiEvent::TurnStarted {
            conversation_id,
            message_id: asst_id,
            turn_id,
        },
        &ctx.shutdown,
    )
    .await;

    let verify_on = ctx.verify_enabled.load(Ordering::Acquire);
    let tools_on = ctx.tools_enabled.load(Ordering::Acquire);
    let mode = if verify_on {
        TurnMode::Verified
    } else if tools_on {
        TurnMode::Agent
    } else {
        TurnMode::Standard
    };

    let bg_cancel = ctx.shutdown.child_token();
    let finalizer = TurnFinalizer::new(
        turn_id,
        conversation_id,
        asst_id,
        persona_id,
        affect_epoch,
        mode,
        text,
        initial_class,
        ctx.model_pref.clone(),
        Instant::now(),
        ctx.repo.clone(),
        ctx.event_tx.clone(),
        queued.cancel,
        ctx.shutdown.clone(),
        bg_cancel,
    );

    let post_req = if verify_on {
        let app_data_evidence = [signals_block.trim(), schedule_block.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let agent_ctx = tools_on.then(|| VerifiedAgentContext {
            tool_repo: ctx.tool_repo.clone(),
            library: ctx.library.clone(),
            calendar: ctx.calendar.clone(),
            signals: ctx.signals.clone(),
            system_preamble: extract_system_preamble(&assembled.messages),
            prior_history: build_prior_history_messages(&assembled.messages),
        });
        run_verified_turn(VerifyTurnArgs {
            pipeline: ctx.verify_pipeline.clone(),
            client: ctx.client.clone(),
            verify_repo: ctx.verify_repo.clone(),
            memory: ctx.memory.clone(),
            persona_mgr: Arc::clone(&ctx.persona_mgr),
            model_id: ctx.model_pref.clone(),
            prompt_messages: assembled.messages,
            recent_history: history,
            app_data_evidence,
            agent_ctx,
            finalizer,
        })
        .await
    } else if tools_on {
        run_agent_turn(AgentTurnArgs {
            client: ctx.client.clone(),
            tool_repo: ctx.tool_repo.clone(),
            memory: ctx.memory.clone(),
            library: ctx.library.clone(),
            calendar: ctx.calendar.clone(),
            signals: ctx.signals.clone(),
            persona_mgr: Arc::clone(&ctx.persona_mgr),
            system_preamble: extract_system_preamble(&assembled.messages),
            prior_history: build_prior_history_messages(&assembled.messages),
            model_pref: ctx.model_pref.clone(),
            finalizer,
        })
        .await
    } else {
        let req = build_streaming_chat_request(
            assembled.messages,
            ctx.model_pref.clone(),
            eff_max,
            assembled.estimated_tokens,
            &tuning,
        );
        run_streaming_turn(ctx, prompt_chars, req, finalizer).await
    };

    if let Some(req) = post_req {
        let bg_cancel_reg = req.bg_cancel.clone();
        let bg_conv = req.conversation_id;
        let handle = spawn_post_turn_pipeline(
            ctx.memory.clone(),
            ctx.client.clone(),
            Arc::clone(&ctx.persona_mgr),
            ctx.event_tx.clone(),
            req.persona_id,
            req.affect_epoch,
            req.user_text,
            req.assistant_text,
            req.model_pref,
            req.initial_class,
            req.bg_cancel,
        );
        ctx.coordinator
            .register_bg_task(bg_conv, bg_cancel_reg, handle);
    }
}

async fn run_streaming_turn(
    ctx: &CommandContext,
    prompt_chars: usize,
    req: ChatRequest,
    mut finalizer: TurnFinalizer,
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
        res = ctx.client.chat_stream(req, cancel.clone()) => res,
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
