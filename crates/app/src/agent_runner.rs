//! Multi-turn Rig agent turn orchestrator forwarding live tool cards to GPUI.
//!
//! 1. Responsibility: Drives `AgentExecutionService::run_turn`, streams `ToolExecutionUpdated`, and persists results.
//! 2. Why it exists: Keeps `turn_runner.rs` under the 500-line ceiling and isolates agent orchestration.
//! 3. Architectural boundaries: Background Tokio worker; never blocks GPUI render thread.
//! 4. Dependencies: `tokio`, `tokio-util`, `companion-{core,agents,calendar,context,engine,library,memory,storage,ui}`.
//! 5. Relationships: Dispatched from `crates/app/src/turn_runner.rs` when `tools_enabled` is ON.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use companion_agents::{
    AgentDefinition, AgentError, AgentExecutionService, AgentServices, to_rig_history,
};
use companion_beacons::BeaconService;
use companion_calendar::CalendarService;
use companion_context::{
    ClassificationDecision, classify_with_dreadnought_async, disambiguate_with_dreadnought,
};
use companion_core::tuning::{current_tuning, global_telemetry};
use companion_core::{
    ConversationId, MessageId, MessageRecord, MessageStatus, PersonaId, ToolExecutionRecord,
    TurnId,
};
use companion_engine::DreadnoughtClient;
use companion_library::LibraryService;
use companion_memory::EngramMemoryService;
use companion_persona::PersonaManager;
use companion_storage::{ChatRepository, ToolRepository};
use companion_ui::UiEvent;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::commands::emit_library_files;
use crate::commands_beacons::emit_beacons_for_persona;
use crate::commands_calendar::emit_calendar_state;
use crate::emotion_appraisal::run_llm_emotion_appraisal;
use crate::turn_runner::{ActiveStreamState, cleanup_stream};

/// Arguments passed to [`run_agent_turn`].
pub(crate) struct AgentTurnArgs {
    pub client: DreadnoughtClient,
    pub repo: ChatRepository,
    pub tool_repo: ToolRepository,
    pub memory: EngramMemoryService,
    pub library: LibraryService,
    pub calendar: CalendarService,
    pub beacons: BeaconService,
    pub persona_mgr: Arc<PersonaManager>,
    pub event_tx: mpsc::Sender<UiEvent>,
    pub active_streams: Arc<Mutex<HashMap<ConversationId, ActiveStreamState>>>,
    pub persona_id: PersonaId,
    pub conversation_id: ConversationId,
    pub message_id: MessageId,
    pub turn_id: TurnId,
    pub system_preamble: String,
    pub prior_history: Vec<MessageRecord>,
    pub user_text: String,
    pub initial_class: ClassificationDecision,
    pub model_pref: Option<String>,
    pub cancel: CancellationToken,
    pub bg_cancel: CancellationToken,
}

/// Runs a bounded multi-turn Rig agent turn and publishes live tool cards and final state.
pub(crate) async fn run_agent_turn(args: AgentTurnArgs) {
    let (tool_tx, mut tool_rx) = mpsc::channel::<ToolExecutionRecord>(64);
    let ui_tx = args.event_tx.clone();
    let forwarder = tokio::spawn(async move {
        while let Some(rec) = tool_rx.recv().await {
            let _ = ui_tx.send(UiEvent::ToolExecutionUpdated(rec)).await;
        }
    });

    let def = AgentDefinition {
        preamble: args.system_preamble,
        model_override: args.model_pref.clone(),
        ..AgentDefinition::default()
    };
    let services = AgentServices {
        persona_id: args.persona_id,
        memory: args.memory.clone(),
        library: args.library.clone(),
        calendar: args.calendar.clone(),
        beacons: args.beacons.clone(),
        tool_repo: args.tool_repo.clone(),
        updates_tx: Some(tool_tx),
    };
    let rig_history = to_rig_history(&args.prior_history);

    let outcome = AgentExecutionService::run_turn(
        &args.client,
        &def,
        &services,
        rig_history,
        &args.user_text,
        args.message_id,
        args.cancel,
    )
    .await;

    // Ensure tool_tx inside `services` is dropped and all queued UI updates flush.
    drop(services);
    let _ = forwarder.await;

    match outcome {
        Ok(res) => {
            let _ = args
                .repo
                .update_message_completion(
                    args.message_id,
                    args.conversation_id,
                    &res.final_text,
                    None,
                    MessageStatus::Completed,
                    None,
                )
                .await;
            let _ = args
                .event_tx
                .send(UiEvent::StreamContentDelta {
                    conversation_id: args.conversation_id,
                    message_id: args.message_id,
                    turn_id: args.turn_id,
                    delta: res.final_text.clone(),
                })
                .await;
            let _ = args
                .event_tx
                .send(UiEvent::StreamFinished {
                    conversation_id: args.conversation_id,
                    message_id: args.message_id,
                    turn_id: args.turn_id,
                    final_content: res.final_text.clone(),
                    final_reasoning: None,
                    token_count: None,
                })
                .await;

            if !res.tool_executions.is_empty() {
                emit_calendar_state(&args.calendar, &args.event_tx).await;
                emit_library_files(&args.library, &args.event_tx).await;
                let toast = res.toast_beacons.into_iter().next();
                emit_beacons_for_persona(&args.beacons, args.persona_id, &args.event_tx, toast)
                    .await;
                if let Ok(facts) = args.memory.list_persona_facts(args.persona_id).await {
                    let _ = args
                        .event_tx
                        .send(UiEvent::MemoryFactsUpdated {
                            persona_id: args.persona_id,
                            fact_count: facts.len(),
                        })
                        .await;
                }
            }

            spawn_post_turn_pipeline(
                args.memory,
                args.client,
                args.persona_mgr,
                args.event_tx,
                args.persona_id,
                args.user_text,
                res.final_text,
                args.model_pref,
                args.initial_class,
                args.bg_cancel,
            );
        }
        Err(AgentError::Cancelled) => {
            let _ = args
                .repo
                .update_message_completion(
                    args.message_id,
                    args.conversation_id,
                    "",
                    None,
                    MessageStatus::Cancelled,
                    None,
                )
                .await;
            let _ = args
                .event_tx
                .send(UiEvent::StreamCancelled {
                    conversation_id: args.conversation_id,
                    message_id: args.message_id,
                    turn_id: args.turn_id,
                    final_content: String::new(),
                    final_reasoning: None,
                })
                .await;
        }
        Err(err) => {
            let err_str = err.to_string();
            let _ = args
                .repo
                .update_message_completion(
                    args.message_id,
                    args.conversation_id,
                    &err_str,
                    None,
                    MessageStatus::Error,
                    None,
                )
                .await;
            let _ = args
                .event_tx
                .send(UiEvent::StreamError {
                    conversation_id: Some(args.conversation_id),
                    message_id: Some(args.message_id),
                    turn_id: Some(args.turn_id),
                    final_content: Some(err_str.clone()),
                    final_reasoning: None,
                    error: err_str,
                })
                .await;
        }
    }

    cleanup_stream(&args.active_streams, args.conversation_id, args.message_id);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_post_turn_pipeline(
    mem: EngramMemoryService,
    cli: DreadnoughtClient,
    persona_mgr: Arc<PersonaManager>,
    tx: mpsc::Sender<UiEvent>,
    pid: PersonaId,
    u_txt: String,
    a_txt: String,
    m_id: Option<String>,
    initial: ClassificationDecision,
    bg_cancel: CancellationToken,
) {
    tokio::spawn(async move {
        let pipe = current_tuning().pipeline.clone();
        if bg_cancel.is_cancelled() {
            return;
        }
        if pipe.post_turn_settle_ms > 0 {
            tokio::select! {
                biased;
                _ = bg_cancel.cancelled() => return,
                _ = tokio::time::sleep(std::time::Duration::from_millis(pipe.post_turn_settle_ms)) => {}
            }
        }
        let final_class = if !pipe.post_turn_classify_enabled {
            initial
        } else {
            tokio::select! {
                biased;
                _ = bg_cancel.cancelled() => return,
                res = async {
                    if pipe.classify_only_when_uncertain {
                        disambiguate_with_dreadnought(&cli, m_id.clone(), &u_txt, initial).await
                    } else {
                        classify_with_dreadnought_async(&cli, m_id.clone(), &u_txt, initial).await
                    }
                } => res,
            }
        };
        if bg_cancel.is_cancelled() {
            return;
        }
        run_llm_emotion_appraisal(
            cli.clone(),
            m_id.clone(),
            persona_mgr,
            tx.clone(),
            u_txt.clone(),
            a_txt.clone(),
            bg_cancel.clone(),
        )
        .await;
        if bg_cancel.is_cancelled() || !pipe.post_turn_extract_enabled {
            return;
        }
        if final_class.category.should_extract_to_engram() {
            let extract_res = tokio::select! {
                biased;
                _ = bg_cancel.cancelled() => return,
                res = mem.extract_turn_facts(pid, &u_txt, &a_txt, &cli, m_id) => res,
            };
            match extract_res {
                Ok(_) => {
                    global_telemetry().record_extract(true);
                    if let Ok(facts) = mem.list_persona_facts(pid).await {
                        let _ = tx
                            .send(UiEvent::MemoryFactsUpdated {
                                persona_id: pid,
                                fact_count: facts.len(),
                            })
                            .await;
                    }
                }
                Err(err) => {
                    global_telemetry().record_extract(false);
                    tracing::debug!(%err, %pid, "Post-turn Engram extraction skipped");
                }
            }
        } else {
            tracing::debug!(
                category = ?final_class.category,
                "Skipping Engram extraction for non-persistent category"
            );
        }
    });
}
