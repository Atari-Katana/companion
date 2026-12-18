//! Multi-turn Rig agent turn orchestrator forwarding live tool cards to GPUI.
//!
//! 1. Responsibility: Drives `AgentExecutionService::run_turn`, streams `ToolExecutionUpdated`, and finalizes turns canonically.
//! 2. Why it exists: Keeps `turn_runner.rs` under the 500-line ceiling and isolates agent orchestration.
//! 3. Architectural boundaries: Background Tokio worker; never blocks GPUI render thread.
//! 4. Dependencies: `tokio`, `tokio-util`, `companion-{core,agents,calendar,context,engine,library,memory,storage,ui}`.
//! 5. Relationships: Dispatched from `crates/app/src/turn_runner.rs` when `tools_enabled` is ON.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use companion_agents::{
    AgentDefinition, AgentError, AgentExecutionService, AgentServices, to_rig_history_from_prompt,
};
use companion_calendar::CalendarService;
use companion_context::{
    ClassificationDecision, classify_with_dreadnought_async, disambiguate_with_dreadnought,
};
use companion_core::perf::PerfRecorder;
use companion_core::tuning::{current_tuning, global_telemetry};
use companion_core::{
    ConversationId, MessageId, PersonaId, ToolExecutionRecord, ToolExecutionStatus, TurnId,
};
use companion_engine::{ChatPromptMessage, DreadnoughtClient};
use companion_library::LibraryService;
use companion_memory::{EngramMemoryService, ExtractionTurnContext};
use companion_persona::PersonaManager;
use companion_signals::SignalService;
use companion_storage::ToolRepository;
use companion_ui::UiEvent;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::commands::emit_library_files;
use crate::commands_calendar::emit_calendar_state;
use crate::commands_signals::emit_signals_for_persona;
use crate::emotion_appraisal::run_llm_emotion_appraisal;
use crate::turn_lifecycle::{
    PostTurnRequest, TurnFinalizer, TurnOutcome, TurnTerminalStatus, send_cancellable_ui,
};
use crate::turn_perf::record_memory_persistence;

/// Arguments passed to [`run_agent_turn`].
pub(crate) struct AgentTurnArgs {
    pub client: DreadnoughtClient,
    pub tool_repo: ToolRepository,
    pub memory: EngramMemoryService,
    pub library: LibraryService,
    pub calendar: CalendarService,
    pub signals: SignalService,
    pub persona_mgr: Arc<PersonaManager>,
    pub system_preamble: String,
    pub prior_history: Vec<ChatPromptMessage>,
    pub model_pref: Option<String>,
    pub finalizer: TurnFinalizer,
}

/// Runs a bounded multi-turn Rig agent turn and settles via the canonical [`TurnFinalizer`].
pub(crate) async fn run_agent_turn(mut args: AgentTurnArgs) -> Option<PostTurnRequest> {
    let cancel = args.finalizer.cancel.clone();
    let shutdown = args.finalizer.shutdown.clone();
    let persona_id = args.finalizer.persona_id;
    let message_id = args.finalizer.message_id;
    let user_text = args.finalizer.user_text.clone();
    let event_tx = args.finalizer.event_tx.clone();

    let (tool_tx, mut tool_rx) = mpsc::channel::<ToolExecutionRecord>(64);
    let ui_tx = event_tx.clone();
    let fwd_cancel = cancel.clone();
    let fwd_shutdown = shutdown.clone();
    let mut forwarder = tokio::spawn(async move {
        let mut saw_completed_tool = false;
        while let Some(rec) = tool_rx.recv().await {
            if rec.status == ToolExecutionStatus::Completed {
                saw_completed_tool = true;
            }
            let _ = send_cancellable_ui(
                &ui_tx,
                UiEvent::ToolExecutionUpdated(rec),
                &fwd_cancel,
                &fwd_shutdown,
            )
            .await;
        }
        saw_completed_tool
    });

    let def = AgentDefinition {
        preamble: args.system_preamble,
        model_override: args.model_pref.clone(),
        ..AgentDefinition::default()
    };
    let services = AgentServices {
        persona_id,
        memory: args.memory.clone(),
        library: args.library.clone(),
        calendar: args.calendar.clone(),
        signals: args.signals.clone(),
        tool_repo: args.tool_repo.clone(),
        updates_tx: Some(tool_tx),
    };
    let rig_history = to_rig_history_from_prompt(&args.prior_history);

    let outcome = AgentExecutionService::run_turn(
        &args.client,
        &def,
        &services,
        rig_history,
        &user_text,
        message_id,
        cancel.clone(),
    )
    .await;

    // Drop `updates_tx` inside `services` then drain tool card forwarder with bounded wait.
    drop(services);
    let mut saw_completed_tool =
        match tokio::time::timeout(Duration::from_secs(1), &mut forwarder).await {
            Ok(Ok(flag)) => flag,
            Ok(Err(_)) => false,
            Err(_) => {
                forwarder.abort();
                false
            }
        };

    let (turn_outcome, toast_signals) = match outcome {
        Ok(res) => {
            if !res.tool_executions.is_empty() {
                saw_completed_tool = true;
            }
            if cancel.is_cancelled() || shutdown.is_cancelled() {
                (
                    TurnOutcome {
                        content: res.final_text,
                        reasoning: None,
                        token_count: None,
                        status: TurnTerminalStatus::Cancelled,
                    },
                    Vec::new(),
                )
            } else {
                let _ = args
                    .finalizer
                    .emit_content_delta(res.final_text.clone())
                    .await;
                (
                    TurnOutcome {
                        content: res.final_text,
                        reasoning: None,
                        token_count: None,
                        status: TurnTerminalStatus::Completed,
                    },
                    res.toast_signals,
                )
            }
        }
        Err(AgentError::Cancelled) => (
            TurnOutcome {
                content: String::new(),
                reasoning: None,
                token_count: None,
                status: TurnTerminalStatus::Cancelled,
            },
            Vec::new(),
        ),
        Err(err) => {
            let status = if cancel.is_cancelled() || shutdown.is_cancelled() {
                TurnTerminalStatus::Cancelled
            } else {
                TurnTerminalStatus::Failed(err.to_string())
            };
            (
                TurnOutcome {
                    content: String::new(),
                    reasoning: None,
                    token_count: None,
                    status,
                },
                Vec::new(),
            )
        }
    };

    if saw_completed_tool
        && !shutdown.is_cancelled()
        && args.persona_mgr.active_snapshot().persona.id == persona_id
    {
        emit_calendar_state(&args.calendar, &event_tx).await;
        emit_library_files(&args.library, &event_tx).await;
        let toast = toast_signals.into_iter().next();
        emit_signals_for_persona(&args.signals, persona_id, &event_tx, toast).await;
        if let Ok(facts) = args.memory.list_persona_facts(persona_id).await {
            let _ = event_tx
                .send(UiEvent::MemoryFactsUpdated {
                    persona_id,
                    fact_count: facts.len(),
                })
                .await;
        }
    }

    args.finalizer.finalize(turn_outcome).await
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_post_turn_pipeline(
    turn_id: TurnId,
    perf_t0: Instant,
    perf_recorder: Option<Arc<PerfRecorder>>,
    mem: EngramMemoryService,
    cli: DreadnoughtClient,
    persona_mgr: Arc<PersonaManager>,
    tx: mpsc::Sender<UiEvent>,
    cid: ConversationId,
    u_msg_id: MessageId,
    a_msg_id: MessageId,
    user_timestamp: DateTime<Utc>,
    pid: PersonaId,
    affect_epoch: u64,
    u_txt: String,
    a_txt: String,
    m_id: Option<String>,
    initial: ClassificationDecision,
    bg_cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let post_start = Instant::now();
        let record_post = |ok: bool, cancelled: bool, op: &str| {
            if let Some(ref rec) = perf_recorder {
                record_memory_persistence(
                    rec,
                    turn_id,
                    perf_t0,
                    post_start,
                    Instant::now(),
                    ok,
                    cancelled,
                    op,
                );
            }
        };
        let pipe = current_tuning().pipeline.clone();
        if bg_cancel.is_cancelled() {
            record_post(false, true, "cancelled_before_start");
            return;
        }
        if pipe.post_turn_settle_ms > 0 {
            tokio::select! {
                biased;
                _ = bg_cancel.cancelled() => {
                    record_post(false, true, "cancelled_settle");
                    return;
                }
                _ = tokio::time::sleep(Duration::from_millis(pipe.post_turn_settle_ms)) => {}
            }
        }
        let final_class = if !pipe.post_turn_classify_enabled {
            initial
        } else {
            tokio::select! {
                biased;
                _ = bg_cancel.cancelled() => {
                    record_post(false, true, "cancelled_classify");
                    return;
                }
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
            record_post(false, true, "cancelled_after_classify");
            return;
        }
        run_llm_emotion_appraisal(
            cli.clone(),
            m_id.clone(),
            persona_mgr,
            pid,
            affect_epoch,
            tx.clone(),
            u_txt.clone(),
            a_txt.clone(),
            bg_cancel.clone(),
        )
        .await;
        if bg_cancel.is_cancelled() || !pipe.post_turn_extract_enabled {
            record_post(
                !bg_cancel.is_cancelled(),
                bg_cancel.is_cancelled(),
                "extract_disabled_or_cancelled",
            );
            return;
        }
        if final_class.category.should_extract_to_engram() {
            let ext_ctx = ExtractionTurnContext {
                conversation_id: Some(cid),
                user_message_id: Some(u_msg_id),
                assistant_message_id: Some(a_msg_id),
                persona_id: pid,
                user_timestamp,
                persistence_category: Some(format!("{:?}", final_class.category)),
                model_id: m_id,
            };
            let extract_res = mem
                .extract_turn_facts_with_context_cancellable(
                    &u_txt, &a_txt, &cli, ext_ctx, &bg_cancel,
                )
                .await;
            match extract_res {
                Ok((_, true)) => {
                    record_post(false, true, "cancelled_extract");
                }
                Ok((_, false)) => {
                    global_telemetry().record_extract(true);
                    if let Ok(facts) = mem.list_persona_facts(pid).await {
                        let _ = tx
                            .send(UiEvent::MemoryFactsUpdated {
                                persona_id: pid,
                                fact_count: facts.len(),
                            })
                            .await;
                    }
                    record_post(true, false, "extract_ok");
                }
                Err(err) => {
                    global_telemetry().record_extract(false);
                    tracing::debug!(%err, %pid, "Post-turn Engram extraction skipped");
                    record_post(false, false, "extract_err");
                }
            }
        } else {
            tracing::debug!(
                category = ?final_class.category,
                "Skipping Engram extraction for non-persistent category"
            );
            record_post(true, false, "skipped_non_persistent");
        }
    })
}
