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
use companion_context::ContextInputs;
use companion_core::{
    ConversationId, EngineHealthState, MessageId, MessageRecord, MessageRole, MessageStatus,
    PersonaId,
};
use companion_engine::{
    ChatPromptMessage, ChatRequest, DreadnoughtClient, StreamEvent, default_chat_stop_sequences,
};
use companion_memory::EngramMemoryService;
use companion_progress::{OperationKind, ProgressService};
use companion_storage::ChatRepository;
use companion_ui::UiEvent;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::agent_runner::{AgentTurnArgs, run_agent_turn, spawn_engram_extraction};
use crate::commands::CommandContext;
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
    if let Ok(mut map) = ctx.active_streams.lock()
        && let Some(prev) = map.remove(&conversation_id)
    {
        prev.cancel.cancel();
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
        let _ = ctx
            .event_tx
            .send(UiEvent::StreamError {
                message_id: None,
                error: format!("failed to persist message: {err}"),
            })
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

    let recalled_facts = match ctx.memory.recall_for_turn(persona_id, &text, 8).await {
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
        .format_upcoming_schedule(Utc::now(), 24)
        .await
        .unwrap_or_default();
    let beacons_block = ctx
        .beacons
        .format_context_block(persona_id, 400)
        .await
        .unwrap_or_default();
    let assembled = ctx.assembler.assemble(
        &ContextInputs {
            persona_system_prompt: &snap.persona.system_prompt,
            emotion_prose: &snap.emotion_prose,
            operational_beacons: &beacons_block,
            operational_schedule: &schedule_block,
            recalled_facts: &recalled_facts,
            history: &history,
        },
        &ctx.memory,
    );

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
        let _ = ctx
            .event_tx
            .send(UiEvent::StreamError {
                message_id: None,
                error: format!("failed to initialize assistant message: {err}"),
            })
            .await;
        return;
    }
    let _ = ctx.event_tx.send(UiEvent::MessageAdded(asst_msg)).await;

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
            event_tx: ctx.event_tx.clone(),
            active_streams: Arc::clone(&ctx.active_streams),
            persona_id,
            conversation_id,
            message_id: asst_id,
            model_id: ctx.model_pref.clone(),
            prompt_messages: assembled.messages,
            recent_history: history,
            app_data_evidence,
            user_text: text,
            initial_class,
            agent_ctx,
            cancel,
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
            event_tx: ctx.event_tx.clone(),
            active_streams: Arc::clone(&ctx.active_streams),
            persona_id,
            conversation_id,
            message_id: asst_id,
            system_preamble: extract_system_preamble(&assembled.messages),
            prior_history: prior_turns(&history),
            user_text: text,
            initial_class,
            model_pref: ctx.model_pref.clone(),
            cancel,
        };
        tokio::spawn(async move {
            run_agent_turn(agent_args).await;
        });
        return;
    }

    let req = ChatRequest {
        model: ctx.model_pref.clone(),
        max_completion_tokens: Some(1024),
        temperature: Some(0.7),
        top_p: Some(0.9),
        presence_penalty: Some(0.6),
        frequency_penalty: Some(0.2),
        stop: default_chat_stop_sequences(),
        ..ChatRequest::new(assembled.messages)
    };
    let turn_ctx = TurnRunArgs {
        client: ctx.client.clone(),
        repo: ctx.repo.clone(),
        memory: ctx.memory.clone(),
        event_tx: ctx.event_tx.clone(),
        active_streams: Arc::clone(&ctx.active_streams),
        persona_id,
        conversation_id,
        message_id: asst_id,
        user_text: text,
        initial_class,
        model_pref: ctx.model_pref.clone(),
        req,
        cancel,
    };

    tokio::spawn(async move {
        run_streaming_turn(turn_ctx).await;
    });
}

struct TurnRunArgs {
    client: DreadnoughtClient,
    repo: ChatRepository,
    memory: EngramMemoryService,
    event_tx: mpsc::Sender<UiEvent>,
    active_streams: Arc<Mutex<HashMap<ConversationId, ActiveStreamState>>>,
    persona_id: PersonaId,
    conversation_id: ConversationId,
    message_id: MessageId,
    user_text: String,
    initial_class: companion_context::ClassificationDecision,
    model_pref: Option<String>,
    req: ChatRequest,
    cancel: CancellationToken,
}

async fn run_streaming_turn(args: TurnRunArgs) {
    let mut rx = match args.client.chat_stream(args.req, args.cancel).await {
        Ok(rx) => rx,
        Err(err) => {
            let status = if matches!(err, companion_engine::EngineError::Cancelled) {
                MessageStatus::Cancelled
            } else {
                MessageStatus::Error
            };
            let _ = args
                .repo
                .update_message_completion(
                    args.message_id,
                    args.conversation_id,
                    "",
                    None,
                    status,
                    None,
                )
                .await;
            if status == MessageStatus::Cancelled {
                let _ = args
                    .event_tx
                    .send(UiEvent::StreamCancelled {
                        message_id: args.message_id,
                    })
                    .await;
            } else {
                let _ = args
                    .event_tx
                    .send(UiEvent::StreamError {
                        message_id: Some(args.message_id),
                        error: err.to_string(),
                    })
                    .await;
            }
            cleanup_stream(&args.active_streams, args.conversation_id, args.message_id);
            return;
        }
    };

    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tok_count = None;
    let mut final_status = MessageStatus::Completed;
    let mut error_msg: Option<String> = None;

    while let Some(item) = rx.recv().await {
        match item {
            Ok(StreamEvent::ContentDelta(delta)) => {
                content.push_str(&delta);
                let _ = args
                    .event_tx
                    .send(UiEvent::StreamContentDelta {
                        message_id: args.message_id,
                        delta,
                    })
                    .await;
            }
            Ok(StreamEvent::ReasoningDelta(delta)) => {
                reasoning.push_str(&delta);
                let _ = args
                    .event_tx
                    .send(UiEvent::StreamReasoningDelta {
                        message_id: args.message_id,
                        delta,
                    })
                    .await;
            }
            Ok(StreamEvent::Usage {
                completion_tokens, ..
            }) => tok_count = Some(completion_tokens),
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

    let r_opt = (!reasoning.is_empty()).then_some(reasoning.as_str());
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

    match final_status {
        MessageStatus::Completed => {
            let _ = args
                .event_tx
                .send(UiEvent::StreamFinished {
                    message_id: args.message_id,
                    token_count: tok_count,
                })
                .await;
            spawn_engram_extraction(
                args.memory,
                args.client,
                args.event_tx,
                args.persona_id,
                args.user_text,
                content,
                args.model_pref,
                args.initial_class,
            );
        }
        MessageStatus::Cancelled => {
            let _ = args
                .event_tx
                .send(UiEvent::StreamCancelled {
                    message_id: args.message_id,
                })
                .await;
        }
        MessageStatus::Error | MessageStatus::Streaming => {
            let _ = args
                .event_tx
                .send(UiEvent::StreamError {
                    message_id: Some(args.message_id),
                    error: error_msg.unwrap_or_else(|| "stream terminated unexpectedly".to_owned()),
                })
                .await;
        }
    }
    cleanup_stream(&args.active_streams, args.conversation_id, args.message_id);
}

fn extract_system_preamble(messages: &[ChatPromptMessage]) -> String {
    messages
        .iter()
        .filter(|m| m.role == "system")
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn prior_turns(history: &[MessageRecord]) -> Vec<MessageRecord> {
    history
        .split_last()
        .map_or_else(Vec::new, |(_, prior)| prior.to_vec())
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

/// Probes Dreadnought `/health` + `/v1/models` under `ProgressService` and emits status.
pub(crate) async fn probe_and_emit(
    client: &DreadnoughtClient,
    event_tx: &mpsc::Sender<UiEvent>,
    progress: &ProgressService,
    model_pref: Option<&str>,
) {
    let op = progress.start(
        "Connecting to Dreadnought",
        OperationKind::EngineConnection,
        true,
    );
    let health = client.health().await;
    let fallback_model = model_pref
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let model_id = if health.state == EngineHealthState::Healthy {
        match client.list_models().await {
            Ok(models) => models
                .into_iter()
                .map(|m| m.id.trim().to_owned())
                .find(|id| !id.is_empty())
                .or(fallback_model),
            Err(_) => fallback_model,
        }
    } else {
        fallback_model
    };
    op.complete();

    let _ = event_tx
        .send(UiEvent::EngineStatus {
            state: health.state,
            model_id,
            latency_ms: health.latency_ms,
            error_summary: health.error_summary,
        })
        .await;
}
