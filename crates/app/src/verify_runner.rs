//! Verified turn runner executing the 7-step Chain of Verification without leaking drafts.
//!
//! 1. Responsibility: Runs `VerificationPipeline` (plus optional Rig tools), forwards stage progress, and saves reports in SQLite.
//! 2. Why it exists: Keeps `turn_runner.rs` well under 500 lines and isolates CoV + tool-draft execution cleanly.
//! 3. Architectural boundaries: Background Tokio turn helper.
//! 4. Dependencies: `tokio`, `tokio-util`, `companion-{agents,beacons,calendar,context,core,engine,library,memory,storage,ui,verify}`.
//! 5. Relationships: Invoked by `crates/app/src/turn_runner.rs` when `verify_enabled` is true.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use companion_agents::{
    AgentDefinition, AgentError, AgentExecutionService, AgentServices, to_rig_history,
};
use companion_beacons::BeaconService;
use companion_calendar::CalendarService;
use companion_context::ClassificationDecision;
use companion_core::{
    ConversationId, MessageId, MessageRecord, MessageStatus, PersonaId, ToolExecutionRecord,
    TurnId,
};
use companion_engine::{ChatPromptMessage, DreadnoughtClient};
use companion_library::LibraryService;
use companion_memory::EngramMemoryService;
use companion_persona::PersonaManager;
use companion_storage::{ChatRepository, ToolRepository, VerifyRepository};
use companion_ui::UiEvent;
use companion_verify::{VerificationPipeline, VerifyError, VerifyTurnRequest};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::agent_runner::spawn_post_turn_pipeline;
use crate::commands::emit_library_files;
use crate::commands_beacons::emit_beacons_for_persona;
use crate::commands_calendar::emit_calendar_state;
use crate::turn_runner::{ActiveStreamState, cleanup_stream};

/// Optional Rig tool-execution context when both `tools_enabled` and `verify_enabled` are ON.
pub(crate) struct VerifiedAgentContext {
    pub tool_repo: ToolRepository,
    pub library: LibraryService,
    pub calendar: CalendarService,
    pub beacons: BeaconService,
    pub system_preamble: String,
    pub prior_history: Vec<MessageRecord>,
}

pub(crate) struct VerifyTurnArgs {
    pub pipeline: VerificationPipeline,
    pub client: DreadnoughtClient,
    pub verify_repo: VerifyRepository,
    pub repo: ChatRepository,
    pub memory: EngramMemoryService,
    pub persona_mgr: Arc<PersonaManager>,
    pub event_tx: mpsc::Sender<UiEvent>,
    pub active_streams: Arc<Mutex<HashMap<ConversationId, ActiveStreamState>>>,
    pub persona_id: PersonaId,
    pub conversation_id: ConversationId,
    pub message_id: MessageId,
    pub turn_id: TurnId,
    pub model_id: Option<String>,
    pub prompt_messages: Vec<ChatPromptMessage>,
    pub recent_history: Vec<MessageRecord>,
    pub app_data_evidence: String,
    pub user_text: String,
    pub initial_class: ClassificationDecision,
    pub agent_ctx: Option<VerifiedAgentContext>,
    pub cancel: CancellationToken,
    pub bg_cancel: CancellationToken,
}

pub(crate) async fn run_verified_turn(args: VerifyTurnArgs) {
    let mut app_data_evidence = args.app_data_evidence;

    let pre_draft = if let Some(ag) = args.agent_ctx {
        let (tool_tx, mut tool_rx) = mpsc::channel::<ToolExecutionRecord>(64);
        let ui_tx = args.event_tx.clone();
        let fwd = tokio::spawn(async move {
            while let Some(rec) = tool_rx.recv().await {
                let _ = ui_tx.send(UiEvent::ToolExecutionUpdated(rec)).await;
            }
        });
        let def = AgentDefinition {
            preamble: ag.system_preamble,
            model_override: args.model_id.clone(),
            ..AgentDefinition::default()
        };
        let services = AgentServices {
            persona_id: args.persona_id,
            memory: args.memory.clone(),
            library: ag.library.clone(),
            calendar: ag.calendar.clone(),
            beacons: ag.beacons.clone(),
            tool_repo: ag.tool_repo,
            updates_tx: Some(tool_tx),
        };
        let rig_history = to_rig_history(&ag.prior_history);
        let agent_res = AgentExecutionService::run_turn(
            &args.client,
            &def,
            &services,
            rig_history,
            &args.user_text,
            args.message_id,
            args.cancel.clone(),
        )
        .await;
        drop(services);
        let _ = fwd.await;

        match agent_res {
            Ok(res) => {
                if !res.tool_executions.is_empty() {
                    emit_calendar_state(&ag.calendar, &args.event_tx).await;
                    emit_library_files(&ag.library, &args.event_tx).await;
                    let toast = res.toast_beacons.into_iter().next();
                    emit_beacons_for_persona(&ag.beacons, args.persona_id, &args.event_tx, toast)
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
                    let tool_summary = format_tool_evidence(&res.tool_executions);
                    if !tool_summary.is_empty() {
                        if !app_data_evidence.trim().is_empty() {
                            app_data_evidence.push_str("\n\n");
                        }
                        app_data_evidence.push_str(&tool_summary);
                    }
                }
                // Pass ONLY tool/app evidence in `app_data_evidence`; `res.final_text` goes solely as `draft`.
                Some(res.final_text)
            }
            Err(AgentError::Cancelled) => {
                finish_cancelled(
                    &args.repo,
                    &args.event_tx,
                    args.message_id,
                    args.conversation_id,
                    args.turn_id,
                )
                .await;
                cleanup_stream(&args.active_streams, args.conversation_id, args.message_id);
                return;
            }
            Err(err) => {
                finish_error(
                    &args.repo,
                    &args.event_tx,
                    args.message_id,
                    args.conversation_id,
                    args.turn_id,
                    err.to_string(),
                )
                .await;
                cleanup_stream(&args.active_streams, args.conversation_id, args.message_id);
                return;
            }
        }
    } else {
        None
    };

    let (stage_tx, mut stage_rx) = mpsc::channel(16);
    let tx_stage = args.event_tx.clone();
    let cid = args.conversation_id;
    let msg_id = args.message_id;
    let turn_id = args.turn_id;
    let stage_fwd = tokio::spawn(async move {
        while let Some(stage) = stage_rx.recv().await {
            let _ = tx_stage
                .send(UiEvent::VerificationProgress {
                    conversation_id: cid,
                    message_id: msg_id,
                    turn_id,
                    stage,
                })
                .await;
        }
    });

    let v_req = VerifyTurnRequest {
        persona_id: args.persona_id,
        message_id: args.message_id,
        model_id: args.model_id.clone(),
        prompt_messages: args.prompt_messages,
        recent_history: args.recent_history,
        app_data_evidence,
    };
    let res = match pre_draft {
        Some(draft) => {
            args.pipeline
                .verify_draft(v_req, draft, Some(stage_tx), args.cancel)
                .await
        }
        None => {
            args.pipeline
                .verify_turn(v_req, Some(stage_tx), args.cancel)
                .await
        }
    };
    let _ = stage_fwd.await;

    match res {
        Ok(outcome) => {
            let _ = args
                .repo
                .update_message_completion(
                    args.message_id,
                    args.conversation_id,
                    &outcome.final_content,
                    None,
                    MessageStatus::Completed,
                    None,
                )
                .await;
            if let Err(err) = args.verify_repo.save_report(&outcome.report).await {
                tracing::warn!(%err, message_id = %args.message_id, "Failed to persist VerificationReport");
            }
            let _ = args
                .event_tx
                .send(UiEvent::StreamContentDelta {
                    conversation_id: args.conversation_id,
                    message_id: args.message_id,
                    turn_id: args.turn_id,
                    delta: outcome.final_content.clone(),
                })
                .await;
            let _ = args
                .event_tx
                .send(UiEvent::VerificationReportReady {
                    conversation_id: args.conversation_id,
                    message_id: args.message_id,
                    turn_id: Some(args.turn_id),
                    report: Box::new(outcome.report),
                })
                .await;
            let _ = args
                .event_tx
                .send(UiEvent::StreamFinished {
                    conversation_id: args.conversation_id,
                    message_id: args.message_id,
                    turn_id: args.turn_id,
                    final_content: outcome.final_content.clone(),
                    final_reasoning: None,
                    token_count: None,
                })
                .await;
            spawn_post_turn_pipeline(
                args.memory,
                args.client,
                args.persona_mgr,
                args.event_tx,
                args.persona_id,
                args.user_text,
                outcome.final_content,
                args.model_id,
                args.initial_class,
                args.bg_cancel,
            );
        }
        Err(VerifyError::Cancelled) => {
            finish_cancelled(
                &args.repo,
                &args.event_tx,
                args.message_id,
                args.conversation_id,
                args.turn_id,
            )
            .await;
        }
        Err(err) => {
            finish_error(
                &args.repo,
                &args.event_tx,
                args.message_id,
                args.conversation_id,
                args.turn_id,
                err.to_string(),
            )
            .await;
        }
    }

    cleanup_stream(&args.active_streams, args.conversation_id, args.message_id);
}

fn format_tool_evidence(records: &[ToolExecutionRecord]) -> String {
    if records.is_empty() {
        return String::new();
    }
    let mut lines = vec!["[EXECUTED TOOL EVIDENCE]".to_owned()];
    for rec in records {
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

async fn finish_cancelled(
    repo: &ChatRepository,
    event_tx: &mpsc::Sender<UiEvent>,
    message_id: MessageId,
    conversation_id: ConversationId,
    turn_id: TurnId,
) {
    let _ = repo
        .update_message_completion(
            message_id,
            conversation_id,
            "",
            None,
            MessageStatus::Cancelled,
            None,
        )
        .await;
    let _ = event_tx
        .send(UiEvent::StreamCancelled {
            conversation_id,
            message_id,
            turn_id,
            final_content: String::new(),
            final_reasoning: None,
        })
        .await;
}

async fn finish_error(
    repo: &ChatRepository,
    event_tx: &mpsc::Sender<UiEvent>,
    message_id: MessageId,
    conversation_id: ConversationId,
    turn_id: TurnId,
    error: String,
) {
    let _ = repo
        .update_message_completion(
            message_id,
            conversation_id,
            &error,
            None,
            MessageStatus::Error,
            None,
        )
        .await;
    let _ = event_tx
        .send(UiEvent::StreamError {
            conversation_id: Some(conversation_id),
            message_id: Some(message_id),
            turn_id: Some(turn_id),
            final_content: Some(error.clone()),
            final_reasoning: None,
            error,
        })
        .await;
}
