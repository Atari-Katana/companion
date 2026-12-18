//! Verified turn runner executing the 7-step Chain of Verification without leaking drafts.
//!
//! 1. Responsibility: Runs `VerificationPipeline` (plus optional Rig tools), forwards stage progress, and saves reports cleanly.
//! 2. Why it exists: Keeps `turn_runner.rs` well under 500 lines and isolates CoV + tool-draft execution cleanly.
//! 3. Architectural boundaries: Background Tokio turn helper.
//! 4. Dependencies: `tokio`, `companion-{agents,signals,calendar,core,engine,library,memory,storage,ui,verify}`.
//! 5. Relationships: Invoked by `crates/app/src/turn_runner.rs` when `verify_enabled` is true.

use std::sync::Arc;
use std::time::Duration;

use companion_agents::{
    AgentDefinition, AgentError, AgentExecutionService, AgentServices, to_rig_history_from_prompt,
};
use companion_calendar::CalendarService;
use companion_core::{
    MessageRecord, ToolExecutionRecord, ToolExecutionStatus, VerificationReport, VerificationStatus,
};
use companion_engine::{ChatPromptMessage, DreadnoughtClient};
use companion_library::LibraryService;
use companion_memory::EngramMemoryService;
use companion_persona::PersonaManager;
use companion_signals::SignalService;
use companion_storage::{ToolRepository, VerifyRepository};
use companion_ui::UiEvent;
use companion_verify::{VerificationPipeline, VerifyError, VerifyTurnRequest};
use tokio::sync::mpsc;

use crate::commands::emit_library_files;
use crate::commands_calendar::emit_calendar_state;
use crate::commands_signals::emit_signals_for_persona;
use crate::turn_lifecycle::{
    PostTurnRequest, TurnFinalizer, TurnOutcome, TurnTerminalStatus, send_cancellable_ui,
};

/// Optional Rig tool-execution context when both `tools_enabled` and `verify_enabled` are ON.
pub(crate) struct VerifiedAgentContext {
    pub tool_repo: ToolRepository,
    pub library: LibraryService,
    pub calendar: CalendarService,
    pub signals: SignalService,
    pub system_preamble: String,
    pub prior_history: Vec<ChatPromptMessage>,
}

pub(crate) struct VerifyTurnArgs {
    pub pipeline: VerificationPipeline,
    pub client: DreadnoughtClient,
    pub verify_repo: VerifyRepository,
    pub memory: EngramMemoryService,
    pub persona_mgr: Arc<PersonaManager>,
    pub model_id: Option<String>,
    pub prompt_messages: Vec<ChatPromptMessage>,
    pub recent_history: Vec<MessageRecord>,
    pub app_data_evidence: String,
    pub agent_ctx: Option<VerifiedAgentContext>,
    pub finalizer: TurnFinalizer,
}

pub(crate) async fn run_verified_turn(mut args: VerifyTurnArgs) -> Option<PostTurnRequest> {
    let cancel = args.finalizer.cancel.clone();
    let shutdown = args.finalizer.shutdown.clone();
    let conversation_id = args.finalizer.conversation_id;
    let message_id = args.finalizer.message_id;
    let turn_id = args.finalizer.turn_id;
    let persona_id = args.finalizer.persona_id;
    let user_text = args.finalizer.user_text.clone();
    let event_tx = args.finalizer.event_tx.clone();

    let mut app_data_evidence = args.app_data_evidence;

    let pre_draft = if let Some(ag) = args.agent_ctx {
        let (tool_tx, mut tool_rx) = mpsc::channel::<ToolExecutionRecord>(64);
        let ui_tx = event_tx.clone();
        let fwd_cancel = cancel.clone();
        let fwd_shutdown = shutdown.clone();
        let mut fwd = tokio::spawn(async move {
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
            preamble: ag.system_preamble,
            model_override: args.model_id.clone(),
            ..AgentDefinition::default()
        };
        let services = AgentServices {
            persona_id,
            memory: args.memory.clone(),
            library: ag.library.clone(),
            calendar: ag.calendar.clone(),
            signals: ag.signals.clone(),
            tool_repo: ag.tool_repo,
            updates_tx: Some(tool_tx),
        };
        let rig_history = to_rig_history_from_prompt(&ag.prior_history);
        let agent_res = AgentExecutionService::run_turn(
            &args.client,
            &def,
            &services,
            rig_history,
            &user_text,
            message_id,
            cancel.clone(),
        )
        .await;
        drop(services);
        let saw_completed_tool = match tokio::time::timeout(Duration::from_secs(1), &mut fwd).await
        {
            Ok(Ok(flag)) => flag,
            Ok(Err(_)) => false,
            Err(_) => {
                fwd.abort();
                false
            }
        };

        match agent_res {
            Ok(res) => {
                if !res.tool_executions.is_empty() || saw_completed_tool {
                    emit_calendar_state(&ag.calendar, &event_tx).await;
                    emit_library_files(&ag.library, &event_tx).await;
                    let toast = res.toast_signals.into_iter().next();
                    emit_signals_for_persona(&ag.signals, persona_id, &event_tx, toast).await;
                    if let Ok(facts) = args.memory.list_persona_facts(persona_id).await {
                        let _ = event_tx
                            .send(UiEvent::MemoryFactsUpdated {
                                persona_id,
                                fact_count: facts.len(),
                            })
                            .await;
                    }
                    let tool_summary = format_tool_evidence(&res.tool_executions);
                    if !tool_summary.is_empty() {
                        if !app_data_evidence.trim().is_empty() {
                            app_data_evidence.push_str("\n\n");
                        }
                        app_data_evidence.push_str(&tool_summary);
                    }
                }
                if cancel.is_cancelled() || shutdown.is_cancelled() {
                    return args
                        .finalizer
                        .finalize(TurnOutcome {
                            content: String::new(),
                            reasoning: None,
                            token_count: None,
                            status: TurnTerminalStatus::Cancelled,
                        })
                        .await;
                }
                Some(res.final_text)
            }
            Err(err) => {
                if saw_completed_tool
                    && !shutdown.is_cancelled()
                    && args.persona_mgr.active_snapshot().persona.id == persona_id
                {
                    emit_calendar_state(&ag.calendar, &event_tx).await;
                    emit_library_files(&ag.library, &event_tx).await;
                    emit_signals_for_persona(&ag.signals, persona_id, &event_tx, None).await;
                }
                let status = if matches!(err, AgentError::Cancelled)
                    || cancel.is_cancelled()
                    || shutdown.is_cancelled()
                {
                    TurnTerminalStatus::Cancelled
                } else {
                    TurnTerminalStatus::Failed(err.to_string())
                };
                return args
                    .finalizer
                    .finalize(TurnOutcome {
                        content: String::new(),
                        reasoning: None,
                        token_count: None,
                        status,
                    })
                    .await;
            }
        }
    } else {
        None
    };

    let (stage_tx, mut stage_rx) = mpsc::channel(16);
    let tx_stage = event_tx.clone();
    let stage_cancel = cancel.clone();
    let stage_shutdown = shutdown.clone();
    let mut stage_fwd = tokio::spawn(async move {
        while let Some(stage) = stage_rx.recv().await {
            let _ = send_cancellable_ui(
                &tx_stage,
                UiEvent::VerificationProgress {
                    conversation_id,
                    message_id,
                    turn_id,
                    stage,
                },
                &stage_cancel,
                &stage_shutdown,
            )
            .await;
        }
    });

    let v_req = VerifyTurnRequest {
        persona_id,
        message_id,
        model_id: args.model_id.clone(),
        prompt_messages: args.prompt_messages,
        recent_history: args.recent_history,
        app_data_evidence,
    };
    let res = match pre_draft {
        Some(draft) => {
            args.pipeline
                .verify_draft(v_req, draft, Some(stage_tx), cancel.clone())
                .await
        }
        None => {
            args.pipeline
                .verify_turn(v_req, Some(stage_tx), cancel.clone())
                .await
        }
    };
    if tokio::time::timeout(Duration::from_secs(1), &mut stage_fwd)
        .await
        .is_err()
    {
        stage_fwd.abort();
    }

    let turn_outcome = match res {
        Ok(_outcome) if cancel.is_cancelled() || shutdown.is_cancelled() => TurnOutcome {
            content: String::new(),
            reasoning: None,
            token_count: None,
            status: TurnTerminalStatus::Cancelled,
        },
        Ok(outcome) => {
            if let Err(err) = args.verify_repo.save_report(&outcome.report).await {
                tracing::warn!(%err, %message_id, "Failed to persist VerificationReport");
            }
            let _ = args
                .finalizer
                .emit_content_delta(outcome.final_content.clone())
                .await;
            let _ = send_cancellable_ui(
                &event_tx,
                UiEvent::VerificationReportReady {
                    conversation_id,
                    message_id,
                    turn_id: Some(turn_id),
                    report: Box::new(outcome.report),
                },
                &cancel,
                &shutdown,
            )
            .await;
            TurnOutcome {
                content: outcome.final_content,
                reasoning: None,
                token_count: None,
                status: TurnTerminalStatus::Completed,
            }
        }
        Err(VerifyError::Cancelled) => TurnOutcome {
            content: String::new(),
            reasoning: None,
            token_count: None,
            status: TurnTerminalStatus::Cancelled,
        },
        Err(err) => {
            if !cancel.is_cancelled() && !shutdown.is_cancelled() {
                let failed_report = VerificationReport {
                    message_id,
                    qa_items: Vec::new(),
                    discrepancies: Vec::new(),
                    was_revised: false,
                    status: VerificationStatus::FailedSafeQualified,
                    claim_verdicts: Vec::new(),
                    created_at: chrono::Utc::now(),
                };
                if let Err(save_err) = args.verify_repo.save_report(&failed_report).await {
                    tracing::warn!(%save_err, %message_id, "Failed to persist failed VerificationReport");
                }
            }
            TurnOutcome {
                content: String::new(),
                reasoning: None,
                token_count: None,
                status: TurnTerminalStatus::Failed(err.to_string()),
            }
        }
    };

    args.finalizer.finalize(turn_outcome).await
}

fn format_tool_evidence(records: &[ToolExecutionRecord]) -> String {
    let eligible: Vec<&ToolExecutionRecord> = records
        .iter()
        .filter(|rec| rec.tool_name != "memory_store")
        .collect();
    if eligible.is_empty() {
        return String::new();
    }
    let mut lines = vec!["[EXECUTED TOOL EVIDENCE]".to_owned()];
    for rec in eligible {
        let outcome = rec
            .result_summary
            .as_deref()
            .map(|s| format!("ok={s}"))
            .or_else(|| rec.error_text.as_deref().map(|e| format!("err={e}")))
            .unwrap_or_else(|| format!("status={}", rec.status.as_str()));
        lines.push(format!(
            "- tool={} args={} {}",
            rec.tool_name, rec.sanitized_args_json, outcome
        ));
    }
    lines.join("\n")
}
