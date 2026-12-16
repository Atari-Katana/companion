//! Streaming turn executor, budgeted context packing, memory extraction, and engine probes.
//!
//! 1. Responsibility: Dispatches turns through `ContextAssembler`, `PersistenceClassifier`, streaming, or CoV.
//! 2. Why it exists: Separates conversational turn execution cleanly from command routing.
//! 3. Architectural boundaries: Background Tokio worker functions; never touches GPUI.
//! 4. Dependencies: `tokio`, `tokio-util`, `chrono`, `tracing`, `companion-*`.
//! 5. Relationships: Invoked from `crates/app/src/commands.rs` and delegates CoV to `verify_runner.rs`.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use companion_context::{
    CalibratedTokenCounter, ContextAssembler, ContextBudgetConfig, ContextInputs,
};
use companion_core::tuning::{current_tuning, global_telemetry};
use companion_core::{
    ConversationId, MessageId, MessageRecord, MessageRole, MessageStatus, PersonaId, TurnId,
};
use companion_engine::{ChatRequest, DreadnoughtClient, StreamEvent};
use companion_memory::EngramMemoryService;
use companion_persona::PersonaManager;
use companion_storage::ChatRepository;
use companion_ui::UiEvent;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::agent_runner::{AgentTurnArgs, run_agent_turn, spawn_post_turn_pipeline};
use crate::commands::CommandContext;
use crate::emotion_appraisal::{
    build_streaming_chat_request, emit_stream_err, extract_system_preamble, handle_stream_open_err,
    prior_turns, record_turn_telemetry, recover_or_fail_empty_content,
};
use crate::settings_store::maybe_auto_rename_conversation;
use crate::verify_runner::{VerifiedAgentContext, VerifyTurnArgs, run_verified_turn};

/// Tracks an in-flight streaming or verified generation for cancellation.
pub(crate) struct ActiveStreamState {
    pub message_id: MessageId,
    pub cancel: CancellationToken,
}

/// Dispatches a user prompt using `PersistenceClassifier`, `ContextAssembler`, and CoV if toggled ON.
pub(crate) async fn dispatch_send_message(
    conversation_id: ConversationId,
    text: String,
    ctx: &CommandContext,
) {
    let tuning = current_tuning();
    if let Ok(mut map) = ctx.active_streams.lock()
        && let Some(prev) = map.remove(&conversation_id)
    {
        prev.cancel.cancel();
    }
    let bg_cancel = ctx.shutdown.child_token();
    if let Ok(mut slot) = ctx.bg_cancel.lock() {
        let prev_bg = std::mem::replace(&mut *slot, bg_cancel.clone());
        if tuning.pipeline.preempt_background_on_send {
            prev_bg.cancel();
        }
    }

    let snap = ctx.persona_mgr.active_snapshot();
    let persona_id = snap.persona.id;
    let initial_class = ctx.classifier.classify(&text);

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
        emit_stream_err(
            &ctx.event_tx,
            Some(conversation_id),
            None,
            None,
            format!("failed to persist message: {err}"),
        )
        .await;
        return;
    }
    let _ = ctx.event_tx.send(UiEvent::MessageAdded(user_msg)).await;

    let (_delta, emotion_view) = ctx.persona_mgr.apply_user_affect(&text);
    let _ = ctx
        .event_tx
        .send(UiEvent::EmotionStateUpdated(emotion_view))
        .await;

    maybe_auto_rename_conversation(conversation_id, persona_id, &text, ctx).await;

    let recall_cap = (tuning.memory.recall_max_results as usize).clamp(1, 32);
    let recalled_facts = match ctx
        .memory
        .recall_for_turn(persona_id, &text, recall_cap)
        .await
    {
        Ok(facts) => facts,
        Err(err) => {
            tracing::warn!(%err, %persona_id, "Engram recall failed; continuing without memory block");
            Vec::new()
        }
    };

    let history = ctx
        .repo
        .list_messages(conversation_id)
        .await
        .unwrap_or_default();
    let schedule_block = ctx
        .calendar
        .format_upcoming_schedule(
            Utc::now(),
            tuning.operations.calendar_lookahead_hours as i64,
        )
        .await
        .unwrap_or_default();
    let beacons_block = ctx
        .beacons
        .format_context_block(
            persona_id,
            tuning.operations.beacons_context_token_budget as usize,
        )
        .await
        .unwrap_or_default();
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
                persona_system_prompt: &snap.persona.system_prompt,
                emotion_prose: &snap.emotion_prose,
                operational_beacons: &beacons_block,
                operational_schedule: &schedule_block,
                recalled_facts: &recalled_facts,
                history: &history,
            },
            &ctx.memory,
            &ctx.token_counter,
        );
    global_telemetry().record_context(history.len(), assembled.retained_history_turns);
    let prompt_chars: usize = assembled.messages.iter().map(|m| m.content.len()).sum();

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
        emit_stream_err(
            &ctx.event_tx,
            Some(conversation_id),
            None,
            None,
            format!("failed to initialize assistant message: {err}"),
        )
        .await;
        return;
    }
    let _ = ctx.event_tx.send(UiEvent::MessageAdded(asst_msg)).await;
    let turn_id = TurnId::new();
    let _ = ctx
        .event_tx
        .send(UiEvent::TurnStarted {
            conversation_id,
            message_id: asst_id,
            turn_id,
        })
        .await;

    let cancel = CancellationToken::new();
    if let Ok(mut map) = ctx.active_streams.lock() {
        map.insert(
            conversation_id,
            ActiveStreamState {
                message_id: asst_id,
                cancel: cancel.clone(),
            },
        );
    }

    let verify_on = ctx.verify_enabled.load(Ordering::Acquire);
    let tools_on = ctx.tools_enabled.load(Ordering::Acquire);
    if verify_on {
        let app_data_evidence = [beacons_block.trim(), schedule_block.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let agent_ctx = tools_on.then(|| VerifiedAgentContext {
            tool_repo: ctx.tool_repo.clone(),
            library: ctx.library.clone(),
            calendar: ctx.calendar.clone(),
            beacons: ctx.beacons.clone(),
            system_preamble: extract_system_preamble(&assembled.messages),
            prior_history: prior_turns(&history),
        });
        let args = VerifyTurnArgs {
            pipeline: ctx.verify_pipeline.clone(),
            client: ctx.client.clone(),
            verify_repo: ctx.verify_repo.clone(),
            repo: ctx.repo.clone(),
            memory: ctx.memory.clone(),
            persona_mgr: Arc::clone(&ctx.persona_mgr),
            event_tx: ctx.event_tx.clone(),
            active_streams: Arc::clone(&ctx.active_streams),
            persona_id,
            conversation_id,
            message_id: asst_id,
            turn_id,
            model_id: ctx.model_pref.clone(),
            prompt_messages: assembled.messages,
            recent_history: history,
            app_data_evidence,
            user_text: text,
            initial_class,
            agent_ctx,
            cancel,
            bg_cancel,
        };
        tokio::spawn(async move {
            run_verified_turn(args).await;
        });
        return;
    }

    if tools_on {
        let agent_args = AgentTurnArgs {
            client: ctx.client.clone(),
            repo: ctx.repo.clone(),
            tool_repo: ctx.tool_repo.clone(),
            memory: ctx.memory.clone(),
            library: ctx.library.clone(),
            calendar: ctx.calendar.clone(),
            beacons: ctx.beacons.clone(),
            persona_mgr: Arc::clone(&ctx.persona_mgr),
            event_tx: ctx.event_tx.clone(),
            active_streams: Arc::clone(&ctx.active_streams),
            persona_id,
            conversation_id,
            message_id: asst_id,
            turn_id,
            system_preamble: extract_system_preamble(&assembled.messages),
            prior_history: prior_turns(&history),
            user_text: text,
            initial_class,
            model_pref: ctx.model_pref.clone(),
            cancel,
            bg_cancel,
        };
        tokio::spawn(async move {
            run_agent_turn(agent_args).await;
        });
        return;
    }

    let req = build_streaming_chat_request(
        assembled.messages,
        ctx.model_pref.clone(),
        eff_max,
        assembled.estimated_tokens,
        &tuning,
    );
    let turn_ctx = TurnRunArgs {
        client: ctx.client.clone(),
        repo: ctx.repo.clone(),
        memory: ctx.memory.clone(),
        persona_mgr: Arc::clone(&ctx.persona_mgr),
        event_tx: ctx.event_tx.clone(),
        active_streams: Arc::clone(&ctx.active_streams),
        token_counter: ctx.token_counter.clone(),
        prompt_chars,
        persona_id,
        conversation_id,
        message_id: asst_id,
        turn_id,
        user_text: text,
        initial_class,
        model_pref: ctx.model_pref.clone(),
        req,
        cancel,
        bg_cancel,
    };

    tokio::spawn(async move {
        run_streaming_turn(turn_ctx).await;
    });
}

struct TurnRunArgs {
    client: DreadnoughtClient,
    repo: ChatRepository,
    memory: EngramMemoryService,
    persona_mgr: Arc<PersonaManager>,
    event_tx: mpsc::Sender<UiEvent>,
    active_streams: Arc<Mutex<HashMap<ConversationId, ActiveStreamState>>>,
    token_counter: CalibratedTokenCounter,
    prompt_chars: usize,
    persona_id: PersonaId,
    conversation_id: ConversationId,
    message_id: MessageId,
    turn_id: TurnId,
    user_text: String,
    initial_class: companion_context::ClassificationDecision,
    model_pref: Option<String>,
    req: ChatRequest,
    cancel: CancellationToken,
    bg_cancel: CancellationToken,
}

async fn run_streaming_turn(args: TurnRunArgs) {
    let turn_t0 = std::time::Instant::now();
    let cancel = args.cancel.clone();
    let mut rx = match args
        .client
        .chat_stream(args.req.clone(), cancel.clone())
        .await
    {
        Ok(rx) => rx,
        Err(err) => {
            handle_stream_open_err(
                &args.repo,
                &args.event_tx,
                args.message_id,
                args.conversation_id,
                args.turn_id,
                err,
            )
            .await;
            cleanup_stream(&args.active_streams, args.conversation_id, args.message_id);
            return;
        }
    };

    let (mut content, mut reasoning) = (String::new(), String::new());
    let (mut tok_count, mut first_ms, mut error_msg) = (None, None, None);
    let mut final_status = MessageStatus::Completed;

    while let Some(item) = rx.recv().await {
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
                first_ms.get_or_insert_with(|| turn_t0.elapsed().as_secs_f64() * 1000.0);
                content.push_str(&clean);
                let _ = args
                    .event_tx
                    .send(UiEvent::StreamContentDelta {
                        conversation_id: args.conversation_id,
                        message_id: args.message_id,
                        turn_id: args.turn_id,
                        delta: clean,
                    })
                    .await;
            }
            Ok(StreamEvent::ReasoningDelta(delta)) => {
                first_ms.get_or_insert_with(|| turn_t0.elapsed().as_secs_f64() * 1000.0);
                reasoning.push_str(&delta);
                let _ = args
                    .event_tx
                    .send(UiEvent::StreamReasoningDelta {
                        conversation_id: args.conversation_id,
                        message_id: args.message_id,
                        turn_id: args.turn_id,
                        delta,
                    })
                    .await;
            }
            Ok(StreamEvent::Usage {
                prompt_tokens,
                completion_tokens,
            }) => {
                args.token_counter
                    .record_observed_ratio(args.prompt_chars, prompt_tokens as usize);
                tok_count = Some(completion_tokens);
            }
            Ok(StreamEvent::Finished { .. }) => {
                final_status = MessageStatus::Completed;
                break;
            }
            Ok(StreamEvent::Cancelled) => {
                final_status = MessageStatus::Cancelled;
                break;
            }
            Err(err) => {
                final_status = MessageStatus::Error;
                error_msg = Some(err.to_string());
                break;
            }
        }
    }

    if final_status == MessageStatus::Completed
        && content.trim().is_empty()
        && !reasoning.trim().is_empty()
        && !cancel.is_cancelled()
    {
        recover_or_fail_empty_content(
            &args.client,
            &args.req,
            &reasoning,
            &cancel,
            &args.event_tx,
            args.conversation_id,
            args.message_id,
            args.turn_id,
            &mut content,
            &mut tok_count,
            &mut final_status,
            &mut error_msg,
        )
        .await;
    }

    let r_opt = (!reasoning.trim().is_empty()).then_some(reasoning.trim());
    let _ = args
        .repo
        .update_message_completion(
            args.message_id,
            args.conversation_id,
            &content,
            r_opt,
            final_status,
            tok_count,
        )
        .await;
    record_turn_telemetry(
        turn_t0,
        first_ms,
        tok_count,
        final_status == MessageStatus::Completed,
        final_status == MessageStatus::Cancelled,
        &content,
    );

    match final_status {
        MessageStatus::Completed => {
            let _ = args
                .event_tx
                .send(UiEvent::StreamFinished {
                    conversation_id: args.conversation_id,
                    message_id: args.message_id,
                    turn_id: args.turn_id,
                    final_content: content.clone(),
                    final_reasoning: r_opt.map(str::to_owned),
                    token_count: tok_count,
                })
                .await;
            spawn_post_turn_pipeline(
                args.memory,
                args.client,
                args.persona_mgr,
                args.event_tx,
                args.persona_id,
                args.user_text,
                content,
                args.model_pref,
                args.initial_class,
                args.bg_cancel,
            );
        }
        MessageStatus::Cancelled => {
            let _ = args
                .event_tx
                .send(UiEvent::StreamCancelled {
                    conversation_id: args.conversation_id,
                    message_id: args.message_id,
                    turn_id: args.turn_id,
                    final_content: content,
                    final_reasoning: r_opt.map(str::to_owned),
                })
                .await;
        }
        MessageStatus::Error | MessageStatus::Streaming => {
            emit_stream_err(
                &args.event_tx,
                Some(args.conversation_id),
                Some(args.message_id),
                Some(args.turn_id),
                error_msg.unwrap_or_else(|| "stream terminated unexpectedly".to_owned()),
            )
            .await;
        }
    }
    cleanup_stream(&args.active_streams, args.conversation_id, args.message_id);
}

pub(crate) fn cleanup_stream(
    active_streams: &Arc<Mutex<HashMap<ConversationId, ActiveStreamState>>>,
    conversation_id: ConversationId,
    message_id: MessageId,
) {
    if let Ok(mut map) = active_streams.lock()
        && map
            .get(&conversation_id)
            .is_some_and(|s| s.message_id == message_id)
    {
        map.remove(&conversation_id);
    }
}
