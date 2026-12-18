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
use companion_core::perf::LifecycleStage;
use companion_core::tuning::{current_tuning, global_telemetry};
use companion_core::{MessageId, MessageRecord, MessageRole, MessageStatus};
use companion_engine::StreamTimingSink;
use companion_ui::UiEvent;

use crate::agent_runner::{AgentTurnArgs, run_agent_turn, spawn_post_turn_pipeline};
use crate::commands::CommandContext;
use crate::emotion_appraisal::{build_streaming_chat_request, extract_system_preamble};
use crate::settings_store::maybe_auto_rename_conversation;
use crate::turn_coordinator::QueuedTurn;
use crate::turn_lifecycle::{TurnFinalizer, TurnMode, send_terminal_ui};
use crate::turn_perf::{CountingTokenEstimator, TurnPerfTracker, gather_pre_context};
use crate::turn_stream::run_streaming_turn;
use crate::verify_runner::{VerifiedAgentContext, VerifyTurnArgs, run_verified_turn};

/// Executes a single queued conversational turn sequentially inside its conversation lane.
pub(crate) async fn execute_turn_in_lane(queued: QueuedTurn, ctx: &CommandContext) {
    if queued.cancel.is_cancelled() || ctx.shutdown.is_cancelled() {
        return;
    }

    let conversation_id = queued.conversation_id;
    let persona_id = queued.persona_id;
    let turn_id = queued.turn_id;
    let mut perf = TurnPerfTracker::new(
        &ctx.perf_recorder,
        turn_id,
        conversation_id,
        persona_id,
        queued.enqueue_at,
    );
    let text = queued.text;

    let pre_aborted =
        queued.superseded || queued.cancel.is_cancelled() || ctx.shutdown.is_cancelled();
    let user_msg = MessageRecord {
        id: MessageId::new(),
        conversation_id,
        persona_id,
        role: MessageRole::User,
        content: text.clone(),
        reasoning_content: None,
        status: if pre_aborted {
            MessageStatus::Cancelled
        } else {
            MessageStatus::Completed
        },
        token_count: None,
        created_at: Utc::now(),
    };
    let user_msg_id = user_msg.id;
    let user_timestamp = user_msg.created_at;
    let user_ins_s = Instant::now();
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
    perf.add_session_span(user_ins_s, Instant::now());
    send_terminal_ui(
        &ctx.event_tx,
        UiEvent::MessageAdded(user_msg),
        &ctx.shutdown,
    )
    .await;

    let emo_s = Instant::now();
    let affect_opt = ctx
        .persona_mgr
        .apply_user_affect_for_persona(persona_id, &text);
    perf.record_stage(
        LifecycleStage::EmotionalAppraisal,
        emo_s,
        Instant::now(),
        affect_opt.is_some(),
        false,
        "user_affect",
    );
    if pre_aborted {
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

    let ren_s = Instant::now();
    maybe_auto_rename_conversation(conversation_id, persona_id, &text, ctx).await;
    perf.add_session_span(ren_s, Instant::now());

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
    let (history_res, recall_res, schedule_block, signals_block) = gather_pre_context(
        ctx,
        conversation_id,
        persona_id,
        &text,
        recall_cap,
        &tuning,
        &mut perf,
    )
    .await;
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

    let pl_s = Instant::now();
    let system_prompt = ctx.persona_mgr.active_system_prompt();
    perf.record_stage(
        LifecycleStage::PersonaLoading,
        pl_s,
        Instant::now(),
        true,
        false,
        "active_system_prompt",
    );
    let initial_class = ctx.classifier.classify(&text);
    let recall_bundle = match recall_res {
        Ok(bundle) => Some(bundle),
        Err(err) => {
            tracing::warn!(%err, %persona_id, "Engram recall failed; continuing without memory block");
            None
        }
    };

    let eff_max = ctx.effective_max_context.load(Ordering::Relaxed);
    let budget_cfg = ContextBudgetConfig {
        max_context_tokens: eff_max,
        completion_reserve_tokens: tuning.context.completion_reserve_tokens as usize,
        operational_pct: tuning.context.operational_pct as usize,
        memory_pct: tuning.context.memory_pct as usize,
    };
    let ctx_s = Instant::now();
    let counting_est = CountingTokenEstimator::new(&ctx.token_counter, perf.t0);
    let assembled = ContextAssembler::new(budget_cfg)
        .with_max_context_tokens(eff_max)
        .assemble_with_estimator(
            &ContextInputs {
                persona_system_prompt: &system_prompt,
                emotion_prose: &emotion_view.prompt_prose,
                operational_signals: &signals_block,
                operational_schedule: &schedule_block,
                recalled_facts: &[],
                evidence_bundle: recall_bundle.as_ref(),
                history: &history,
            },
            &ctx.memory,
            &counting_est,
        );
    perf.record_context_and_tokens(ctx_s, Instant::now(), &counting_est);
    global_telemetry().record_context(history.len(), assembled.retained_history_turns);
    let prompt_chars: usize = assembled.messages.iter().map(|m| m.content.len()).sum();

    if queued.cancel.is_cancelled() || ctx.shutdown.is_cancelled() {
        let _ = ctx
            .repo
            .update_message_completion(
                user_msg_id,
                conversation_id,
                &text,
                None,
                MessageStatus::Cancelled,
                None,
            )
            .await;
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
    let perf_t0 = perf.t0;
    let mut finalizer = TurnFinalizer::new(
        turn_id,
        conversation_id,
        asst_id,
        user_msg_id,
        user_timestamp,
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
    let recalled_n = recall_bundle.as_ref().map_or(0, |b| b.current.len());
    let hist_n = history.len();
    let retained_n = assembled.retained_history_turns;

    let post_req = if verify_on {
        finalizer.attach_perf(
            Arc::clone(&ctx.perf_recorder),
            perf,
            recalled_n,
            hist_n,
            retained_n,
        );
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
        let verify_history: Vec<_> = companion_context::filter_history_records(
            &history,
            companion_context::HistoryPolicy::default(),
        )
        .into_iter()
        .filter(|m| m.id != user_msg_id)
        .cloned()
        .collect();
        run_verified_turn(VerifyTurnArgs {
            pipeline: ctx.verify_pipeline.clone(),
            client: ctx.client.clone(),
            verify_repo: ctx.verify_repo.clone(),
            memory: ctx.memory.clone(),
            persona_mgr: Arc::clone(&ctx.persona_mgr),
            model_id: ctx.model_pref.clone(),
            prompt_messages: assembled.messages,
            recent_history: verify_history,
            app_data_evidence,
            agent_ctx,
            finalizer,
        })
        .await
    } else if tools_on {
        finalizer.attach_perf(
            Arc::clone(&ctx.perf_recorder),
            perf,
            recalled_n,
            hist_n,
            retained_n,
        );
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
        let pc_s = Instant::now();
        let req = build_streaming_chat_request(
            assembled.messages,
            ctx.model_pref.clone(),
            eff_max,
            assembled.estimated_tokens,
            &tuning,
        );
        perf.record_stage(
            LifecycleStage::PromptConstruction,
            pc_s,
            Instant::now(),
            true,
            false,
            "build_chat_req",
        );
        finalizer.attach_perf(
            Arc::clone(&ctx.perf_recorder),
            perf,
            recalled_n,
            hist_n,
            retained_n,
        );
        let sink = Arc::new(StreamTimingSink::new(perf_t0));
        finalizer.set_stream_timing(Arc::clone(&sink));
        run_streaming_turn(ctx, prompt_chars, req, finalizer, sink).await
    };

    if let Some(req) = post_req {
        let bg_cancel_reg = req.bg_cancel.clone();
        let bg_conv = req.conversation_id;
        let handle = spawn_post_turn_pipeline(
            req.turn_id,
            req.perf_t0,
            req.perf_recorder,
            ctx.memory.clone(),
            ctx.client.clone(),
            Arc::clone(&ctx.persona_mgr),
            ctx.event_tx.clone(),
            req.conversation_id,
            req.user_message_id,
            req.assistant_message_id,
            req.user_timestamp,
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
