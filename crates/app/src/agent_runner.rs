//! Multi-turn Rig agent turn orchestrator forwarding live tool cards to GPUI.
//!
//! 1. Responsibility: Drives `AgentExecutionService::run_turn`, streams `ToolExecutionUpdated`, and persists results.
//! 2. Why it exists: Keeps `turn_runner.rs` under the 500-line ceiling and isolates agent orchestration.
//! 3. Architectural boundaries: Background Tokio worker; never blocks GPUI render thread.
//! 4. Dependencies: `tokio`, `tokio-util`, `dreadnought-{core,agents,calendar,context,engine,library,memory,storage,ui}`.
//! 5. Relationships: Dispatched from `crates/app/src/turn_runner.rs` when `tools_enabled` is ON.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use dreadnought_agents::{
    AgentDefinition, AgentError, AgentExecutionService, AgentServices, to_rig_history,
};
use dreadnought_beacons::BeaconService;
use dreadnought_calendar::CalendarService;
use dreadnought_context::{ClassificationDecision, disambiguate_with_dreadnought};
use dreadnought_core::{
    ConversationId, MessageId, MessageRecord, MessageStatus, PersonaId, ToolExecutionRecord,
};
use dreadnought_engine::DreadnoughtClient;
use dreadnought_library::LibraryService;
use dreadnought_memory::EngramMemoryService;
use dreadnought_storage::{ChatRepository, ToolRepository};
use dreadnought_ui::UiEvent;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::commands::emit_library_files;
use crate::commands_beacons::emit_beacons_for_persona;
use crate::commands_calendar::emit_calendar_state;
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
    pub event_tx: mpsc::Sender<UiEvent>,
    pub active_streams: Arc<Mutex<HashMap<ConversationId, ActiveStreamState>>>,
    pub persona_id: PersonaId,
    pub conversation_id: ConversationId,
    pub message_id: MessageId,
    pub system_preamble: String,
    pub prior_history: Vec<MessageRecord>,
    pub user_text: String,
    pub initial_class: ClassificationDecision,
    pub model_pref: Option<String>,
    pub cancel: CancellationToken,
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
                    message_id: args.message_id,
                    delta: res.final_text.clone(),
                })
                .await;
            let _ = args
                .event_tx
                .send(UiEvent::StreamFinished {
                    message_id: args.message_id,
                    token_count: None,
                })
                .await;

            if !res.tool_executions.is_empty() {
                emit_calendar_state(&args.calendar, &args.event_tx).await;
                emit_library_files(&args.library, &args.event_tx).await;
                emit_beacons_for_persona(&args.beacons, args.persona_id, &args.event_tx, None)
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

            let mem = args.memory.clone();
            let cli = args.client.clone();
            let tx = args.event_tx.clone();
            let pid = args.persona_id;
            let u_txt = args.user_text;
            let a_txt = res.final_text;
            let m_id = args.model_pref;
            let initial = args.initial_class;
            tokio::spawn(async move {
                let final_class =
                    disambiguate_with_dreadnought(&cli, m_id.clone(), &u_txt, initial).await;
                if !final_class.category.should_extract_to_engram() {
                    return;
                }
                if mem
                    .extract_turn_facts(pid, &u_txt, &a_txt, &cli, m_id)
                    .await
                    .is_ok()
                    && let Ok(facts) = mem.list_persona_facts(pid).await
                {
                    let _ = tx
                        .send(UiEvent::MemoryFactsUpdated {
                            persona_id: pid,
                            fact_count: facts.len(),
                        })
                        .await;
                }
            });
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
                    message_id: args.message_id,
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
                    message_id: Some(args.message_id),
                    error: err_str,
                })
                .await;
        }
    }

    cleanup_stream(&args.active_streams, args.conversation_id, args.message_id);
}
