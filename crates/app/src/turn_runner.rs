//! Streaming turn executor, budgeted context packing, memory extraction, and engine probes.
//!
//! 1. Responsibility: Dispatches turns through `ContextAssembler`, `PersistenceClassifier`, streaming, or CoV.
//! 2. Why it exists: Separates conversational turn execution cleanly from command routing.
//! 3. Architectural boundaries: Background Tokio worker functions; never touches GPUI.
//! 4. Dependencies: `tokio`, `tokio-util`, `chrono`, `tracing`, `dreadnought-*`.
//! 5. Relationships: Invoked from `crates/app/src/commands.rs` and delegates CoV to `verify_runner.rs`.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use dreadnought_context::{ContextInputs, disambiguate_with_dreadnought};
use dreadnought_core::{
    ConversationId, EngineHealthState, MessageId, MessageRecord, MessageRole, MessageStatus,
    PersonaId,
};
use dreadnought_engine::{ChatRequest, DreadnoughtClient, StreamEvent};
use dreadnought_memory::EngramMemoryService;
use dreadnought_progress::{OperationKind, ProgressService};
use dreadnought_storage::ChatRepository;
use dreadnought_ui::UiEvent;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::agent_runner::{AgentTurnArgs, run_agent_turn};
use crate::commands::CommandContext;
use crate::verify_runner::{VerifyTurnArgs, run_verified_turn};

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

    if let Ok(convs) = ctx.repo.list_conversations(persona_id).await
        && let Some(c) = convs.iter().find(|c| c.id == conversation_id)
        && c.title == "General"
    {
        let snippet: String = text.chars().take(36).collect();
        let _ = ctx
            .repo
            .rename_conversation(conversation_id, &snippet)
            .await;
    }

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

    if ctx.verify_enabled.load(Ordering::Acquire) {
        let args = VerifyTurnArgs {
            pipeline: ctx.verify_pipeline.clone(),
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
            cancel,
        };
        tokio::spawn(async move {
            run_verified_turn(args).await;
        });
        return;
    }

    if ctx.tools_enabled.load(Ordering::Acquire) {
        let system_preamble = assembled
            .messages
            .iter()
            .filter(|m| m.role == "system")
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let prior_history = history
            .split_last()
            .map_or_else(Vec::new, |(_, prior)| prior.to_vec());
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
            system_preamble,
            prior_history,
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
    initial_class: dreadnought_context::ClassificationDecision,
    model_pref: Option<String>,
    req: ChatRequest,
    cancel: CancellationToken,
}

async fn run_streaming_turn(args: TurnRunArgs) {
    let mut rx = match args.client.chat_stream(args.req, args.cancel).await {
        Ok(rx) => rx,
        Err(err) => {
            let status = if matches!(err, dreadnought_engine::EngineError::Cancelled) {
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
            let mem = args.memory.clone();
            let cli = args.client.clone();
            let tx = args.event_tx.clone();
            let pid = args.persona_id;
            let u_txt = args.user_text;
            let a_txt = content;
            let m_id = args.model_pref;
            let initial = args.initial_class;
            tokio::spawn(async move {
                let final_class =
                    disambiguate_with_dreadnought(&cli, m_id.clone(), &u_txt, initial).await;
                if !final_class.category.should_extract_to_engram() {
                    tracing::debug!(
                        category = ?final_class.category,
                        "Skipping Engram extraction for non-persistent category"
                    );
                    return;
                }
                if let Err(err) = mem
                    .extract_turn_facts(pid, &u_txt, &a_txt, &cli, m_id)
                    .await
                {
                    tracing::debug!(%err, %pid, "Post-turn Engram extraction skipped");
                } else if let Ok(facts) = mem.list_persona_facts(pid).await {
                    let _ = tx
                        .send(UiEvent::MemoryFactsUpdated {
                            persona_id: pid,
                            fact_count: facts.len(),
                        })
                        .await;
                }
            });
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
    let model_id = if health.state == EngineHealthState::Healthy {
        match client.list_models().await {
            Ok(models) => models
                .into_iter()
                .next()
                .map(|m| m.id)
                .or_else(|| model_pref.map(str::to_owned)),
            Err(_) => model_pref.map(str::to_owned),
        }
    } else {
        model_pref.map(str::to_owned)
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
