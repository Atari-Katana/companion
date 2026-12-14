//! Verified turn runner executing the 7-step Chain of Verification without leaking drafts.
//!
//! 1. Responsibility: Runs `VerificationPipeline`, forwards stage progress, and saves reports in SQLite.
//! 2. Why it exists: Keeps `turn_runner.rs` well under 500 lines and isolates CoV execution cleanly.
//! 3. Architectural boundaries: Background Tokio turn helper.
//! 4. Dependencies: `tokio`, `tokio-util`, `dreadnought-{core,memory,storage,ui,verify}`.
//! 5. Relationships: Invoked by `crates/app/src/turn_runner.rs` when `verify_enabled` is true.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use dreadnought_core::{ConversationId, MessageId, MessageStatus, PersonaId};
use dreadnought_engine::ChatPromptMessage;
use dreadnought_memory::EngramMemoryService;
use dreadnought_storage::{ChatRepository, VerifyRepository};
use dreadnought_ui::UiEvent;
use dreadnought_verify::{VerificationPipeline, VerifyError, VerifyTurnRequest};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::turn_runner::{ActiveStreamState, cleanup_stream};

pub(crate) struct VerifyTurnArgs {
    pub pipeline: VerificationPipeline,
    pub verify_repo: VerifyRepository,
    pub repo: ChatRepository,
    pub memory: EngramMemoryService,
    pub event_tx: mpsc::Sender<UiEvent>,
    pub active_streams: Arc<Mutex<HashMap<ConversationId, ActiveStreamState>>>,
    pub persona_id: PersonaId,
    pub conversation_id: ConversationId,
    pub message_id: MessageId,
    pub model_id: Option<String>,
    pub prompt_messages: Vec<ChatPromptMessage>,
    pub recent_history: Vec<dreadnought_core::MessageRecord>,
    pub cancel: CancellationToken,
}

pub(crate) async fn run_verified_turn(args: VerifyTurnArgs) {
    let (stage_tx, mut stage_rx) = mpsc::channel(16);
    let tx_stage = args.event_tx.clone();
    let msg_id = args.message_id;
    let stage_fwd = tokio::spawn(async move {
        while let Some(stage) = stage_rx.recv().await {
            let _ = tx_stage
                .send(UiEvent::VerificationProgress {
                    message_id: msg_id,
                    stage,
                })
                .await;
        }
    });

    let res = args
        .pipeline
        .verify_turn(
            VerifyTurnRequest {
                persona_id: args.persona_id,
                message_id: args.message_id,
                model_id: args.model_id,
                prompt_messages: args.prompt_messages,
                recent_history: args.recent_history,
                app_data_evidence: String::new(),
            },
            Some(stage_tx),
            args.cancel,
        )
        .await;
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
                    message_id: args.message_id,
                    delta: outcome.final_content,
                })
                .await;
            let _ = args
                .event_tx
                .send(UiEvent::VerificationReportReady {
                    message_id: args.message_id,
                    report: Box::new(outcome.report),
                })
                .await;
            let _ = args
                .event_tx
                .send(UiEvent::StreamFinished {
                    message_id: args.message_id,
                    token_count: None,
                })
                .await;
            let _ = &args.memory;
        }
        Err(VerifyError::Cancelled) => {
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
            let _ = args
                .repo
                .update_message_completion(
                    args.message_id,
                    args.conversation_id,
                    "",
                    None,
                    MessageStatus::Error,
                    None,
                )
                .await;
            let _ = args
                .event_tx
                .send(UiEvent::StreamError {
                    message_id: Some(args.message_id),
                    error: err.to_string(),
                })
                .await;
        }
    }

    cleanup_stream(&args.active_streams, args.conversation_id, args.message_id);
}
