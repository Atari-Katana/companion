//! Canonical conversational turn lifecycle state machine and unified single-shot finalizer.
//!
//! 1. Responsibility: Tracks explicit turn states, enforces cancel precedence, persists outcomes, and emits UI events.
//! 2. Why it exists: Eliminates lifecycle divergence across standard, agent, and verification execution paths.
//! 3. Architectural boundaries: Background Tokio worker helper; never touches GPUI threads.
//! 4. Dependencies: `tokio`, `tokio-util`, `tracing`, `companion-{core,context,storage,ui}`.
//! 5. Relationships: Shared by `turn_runner.rs`, `agent_runner.rs`, `verify_runner.rs`, and `turn_coordinator.rs`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use companion_context::ClassificationDecision;
use companion_core::perf::PerfRecorder;
use companion_core::{ConversationId, MessageId, MessageStatus, PersonaId, TurnId};
use companion_engine::StreamTimingSink;
use companion_storage::ChatRepository;
use companion_ui::UiEvent;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::emotion_appraisal::record_turn_telemetry;
use crate::turn_perf::{TurnPerfTracker, TurnTraceMeta};

const TERMINAL_UI_SEND_TIMEOUT: Duration = Duration::from_millis(500);

/// Explicit lifecycle stages traversed by every conversational turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum TurnLifecycleState {
    Created,
    Queued,
    Running,
    Streaming,
    Finalizing,
    Completed,
    Cancelled,
    Failed,
}

/// Execution engine driving a conversational turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnMode {
    Standard,
    Agent,
    Verified,
}

/// Terminal disposition passed into [`TurnFinalizer::finalize`].
#[derive(Debug, Clone)]
pub(crate) enum TurnTerminalStatus {
    Completed,
    Cancelled,
    Failed(String),
}

/// Complete terminal payload supplied once by standard, agent, or CoV execution.
#[derive(Debug, Clone)]
pub(crate) struct TurnOutcome {
    pub content: String,
    pub reasoning: Option<String>,
    pub token_count: Option<u32>,
    pub status: TurnTerminalStatus,
}

/// Approved background post-turn work emitted only after successful DB finalization.
pub(crate) struct PostTurnRequest {
    pub turn_id: TurnId,
    pub perf_t0: Instant,
    pub perf_recorder: Option<Arc<PerfRecorder>>,
    pub conversation_id: ConversationId,
    pub user_message_id: MessageId,
    pub assistant_message_id: MessageId,
    pub user_timestamp: DateTime<Utc>,
    pub persona_id: PersonaId,
    pub affect_epoch: u64,
    pub user_text: String,
    pub assistant_text: String,
    pub model_pref: Option<String>,
    pub initial_class: ClassificationDecision,
    pub bg_cancel: CancellationToken,
}

/// Affine single-finalization owner for an assistant generation turn (`Drop` guards against leaks).
#[must_use]
pub(crate) struct TurnFinalizer {
    pub turn_id: TurnId,
    pub conversation_id: ConversationId,
    pub message_id: MessageId,
    pub user_message_id: MessageId,
    pub user_timestamp: DateTime<Utc>,
    pub persona_id: PersonaId,
    pub affect_epoch: u64,
    pub mode: TurnMode,
    pub state: TurnLifecycleState,
    pub user_text: String,
    pub initial_class: ClassificationDecision,
    pub model_pref: Option<String>,
    pub turn_t0: Instant,
    pub first_ms: Option<f64>,
    pub first_delivered_at: Option<Instant>,
    pub repo: ChatRepository,
    pub event_tx: mpsc::Sender<UiEvent>,
    pub cancel: CancellationToken,
    pub shutdown: CancellationToken,
    pub bg_cancel: CancellationToken,
    perf_recorder: Option<Arc<PerfRecorder>>,
    perf_tracker: Option<TurnPerfTracker>,
    stream_timing: Option<Arc<StreamTimingSink>>,
    recalled_facts: usize,
    history_loaded: usize,
    history_retained: usize,
    prompt_tokens: Option<u32>,
    finalized: bool,
}

impl TurnFinalizer {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        turn_id: TurnId,
        conversation_id: ConversationId,
        message_id: MessageId,
        user_message_id: MessageId,
        user_timestamp: DateTime<Utc>,
        persona_id: PersonaId,
        affect_epoch: u64,
        mode: TurnMode,
        user_text: String,
        initial_class: ClassificationDecision,
        model_pref: Option<String>,
        turn_t0: Instant,
        repo: ChatRepository,
        event_tx: mpsc::Sender<UiEvent>,
        cancel: CancellationToken,
        shutdown: CancellationToken,
        bg_cancel: CancellationToken,
    ) -> Self {
        Self {
            turn_id,
            conversation_id,
            message_id,
            user_message_id,
            user_timestamp,
            persona_id,
            affect_epoch,
            mode,
            state: TurnLifecycleState::Running,
            user_text,
            initial_class,
            model_pref,
            turn_t0,
            first_ms: None,
            first_delivered_at: None,
            repo,
            event_tx,
            cancel,
            shutdown,
            bg_cancel,
            perf_recorder: None,
            perf_tracker: None,
            stream_timing: None,
            recalled_facts: 0,
            history_loaded: 0,
            history_retained: 0,
            prompt_tokens: None,
            finalized: false,
        }
    }

    pub(crate) fn attach_perf(
        &mut self,
        recorder: Arc<PerfRecorder>,
        tracker: TurnPerfTracker,
        recalled_facts: usize,
        history_loaded: usize,
        history_retained: usize,
    ) {
        self.perf_recorder = Some(recorder);
        self.perf_tracker = Some(tracker);
        self.recalled_facts = recalled_facts;
        self.history_loaded = history_loaded;
        self.history_retained = history_retained;
    }

    pub(crate) fn set_stream_timing(&mut self, sink: Arc<StreamTimingSink>) {
        self.stream_timing = Some(sink);
    }

    pub(crate) fn set_prompt_tokens(&mut self, prompt_tokens: u32) {
        self.prompt_tokens = Some(prompt_tokens);
    }

    pub(crate) async fn emit_content_delta(&mut self, delta: String) -> bool {
        if delta.is_empty() || self.cancel.is_cancelled() || self.shutdown.is_cancelled() {
            return false;
        }
        self.state = TurnLifecycleState::Streaming;
        self.first_ms
            .get_or_insert_with(|| self.turn_t0.elapsed().as_secs_f64() * 1000.0);
        let sent = send_cancellable_ui(
            &self.event_tx,
            UiEvent::StreamContentDelta {
                conversation_id: self.conversation_id,
                message_id: self.message_id,
                turn_id: self.turn_id,
                delta,
            },
            &self.cancel,
            &self.shutdown,
        )
        .await;
        if sent && self.first_delivered_at.is_none() {
            self.first_delivered_at = Some(Instant::now());
        }
        sent
    }

    pub(crate) async fn emit_reasoning_delta(&mut self, delta: String) -> bool {
        if delta.is_empty() || self.cancel.is_cancelled() || self.shutdown.is_cancelled() {
            return false;
        }
        self.state = TurnLifecycleState::Streaming;
        self.first_ms
            .get_or_insert_with(|| self.turn_t0.elapsed().as_secs_f64() * 1000.0);
        let sent = send_cancellable_ui(
            &self.event_tx,
            UiEvent::StreamReasoningDelta {
                conversation_id: self.conversation_id,
                message_id: self.message_id,
                turn_id: self.turn_id,
                delta,
            },
            &self.cancel,
            &self.shutdown,
        )
        .await;
        if sent && self.first_delivered_at.is_none() {
            self.first_delivered_at = Some(Instant::now());
        }
        sent
    }

    /// Persists the authoritative terminal message state to SQLite and notifies the UI exactly once.
    pub(crate) async fn finalize(mut self, outcome: TurnOutcome) -> Option<PostTurnRequest> {
        let finalize_start = Instant::now();
        self.state = TurnLifecycleState::Finalizing;
        self.finalized = true;

        let effective_status = if self.cancel.is_cancelled()
            && !matches!(outcome.status, TurnTerminalStatus::Cancelled)
        {
            TurnTerminalStatus::Cancelled
        } else {
            outcome.status
        };

        let reasoning_clean = outcome
            .reasoning
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let (db_status, mut persisted_content, err_opt) = match effective_status {
            TurnTerminalStatus::Completed => (MessageStatus::Completed, outcome.content, None),
            TurnTerminalStatus::Cancelled => (MessageStatus::Cancelled, outcome.content, None),
            TurnTerminalStatus::Failed(err_msg) => {
                let text = if outcome.content.trim().is_empty() {
                    err_msg.clone()
                } else {
                    outcome.content
                };
                (MessageStatus::Error, text, Some(err_msg))
            }
        };

        let tok_for_db = (db_status == MessageStatus::Completed)
            .then_some(outcome.token_count)
            .flatten();

        if let Err(db_err) = self
            .repo
            .update_message_completion(
                self.message_id,
                self.conversation_id,
                &persisted_content,
                reasoning_clean.as_deref(),
                db_status,
                tok_for_db,
            )
            .await
        {
            tracing::warn!(
                %db_err,
                turn_id = %self.turn_id,
                conversation_id = %self.conversation_id,
                message_id = %self.message_id,
                mode = ?self.mode,
                "Failed to persist terminal assistant message"
            );
            record_turn_telemetry(self.turn_t0, self.first_ms, tok_for_db, false, false, "");
            self.state = TurnLifecycleState::Failed;

            let err_str = db_err.to_string();
            if !self.shutdown.is_cancelled() && !err_str.contains("not found") {
                send_terminal_ui(
                    &self.event_tx,
                    UiEvent::StreamError {
                        conversation_id: Some(self.conversation_id),
                        message_id: Some(self.message_id),
                        turn_id: Some(self.turn_id),
                        final_content: None,
                        final_reasoning: None,
                        error: format!("failed to persist message: {err_str}"),
                    },
                    &self.shutdown,
                )
                .await;
            }
            return None;
        }

        record_turn_telemetry(
            self.turn_t0,
            self.first_ms,
            tok_for_db,
            db_status == MessageStatus::Completed,
            db_status == MessageStatus::Cancelled,
            &persisted_content,
        );

        let need_post_turn = db_status == MessageStatus::Completed
            && !self.cancel.is_cancelled()
            && !self.shutdown.is_cancelled();

        let ev = match db_status {
            MessageStatus::Completed => {
                self.state = TurnLifecycleState::Completed;
                let final_content = if need_post_turn {
                    persisted_content.clone()
                } else {
                    std::mem::take(&mut persisted_content)
                };
                UiEvent::StreamFinished {
                    conversation_id: self.conversation_id,
                    message_id: self.message_id,
                    turn_id: self.turn_id,
                    final_content,
                    final_reasoning: reasoning_clean,
                    token_count: tok_for_db,
                }
            }
            MessageStatus::Cancelled => {
                self.state = TurnLifecycleState::Cancelled;
                UiEvent::StreamCancelled {
                    conversation_id: self.conversation_id,
                    message_id: self.message_id,
                    turn_id: self.turn_id,
                    final_content: std::mem::take(&mut persisted_content),
                    final_reasoning: reasoning_clean,
                }
            }
            MessageStatus::Error | MessageStatus::Streaming => {
                self.state = TurnLifecycleState::Failed;
                let error = err_opt.unwrap_or_else(|| "turn failed unexpectedly".to_owned());
                UiEvent::StreamError {
                    conversation_id: Some(self.conversation_id),
                    message_id: Some(self.message_id),
                    turn_id: Some(self.turn_id),
                    final_content: Some(std::mem::take(&mut persisted_content)),
                    final_reasoning: reasoning_clean,
                    error,
                }
            }
        };
        send_terminal_ui(&self.event_tx, ev, &self.shutdown).await;
        let finalize_end = Instant::now();
        let perf_t0 = self.perf_tracker.as_ref().map_or(self.turn_t0, |t| t.t0);
        if let (Some(recorder), Some(tracker)) =
            (self.perf_recorder.as_ref(), self.perf_tracker.take())
        {
            let mode_str = match self.mode {
                TurnMode::Standard => "standard",
                TurnMode::Agent => "agent",
                TurnMode::Verified => "verified",
            };
            tracker.finish_and_record(
                recorder,
                self.stream_timing.as_deref(),
                self.first_delivered_at,
                finalize_start,
                finalize_end,
                TurnTraceMeta {
                    mode: mode_str,
                    ok: db_status == MessageStatus::Completed,
                    cancelled: db_status == MessageStatus::Cancelled,
                    prompt_tokens: self.prompt_tokens,
                    completion_tokens: tok_for_db,
                    recalled_facts: self.recalled_facts,
                    history_loaded: self.history_loaded,
                    history_retained: self.history_retained,
                },
            );
        }

        if need_post_turn && !self.cancel.is_cancelled() && !self.shutdown.is_cancelled() {
            Some(PostTurnRequest {
                turn_id: self.turn_id,
                perf_t0,
                perf_recorder: self.perf_recorder.clone(),
                conversation_id: self.conversation_id,
                user_message_id: self.user_message_id,
                assistant_message_id: self.message_id,
                user_timestamp: self.user_timestamp,
                persona_id: self.persona_id,
                affect_epoch: self.affect_epoch,
                user_text: std::mem::take(&mut self.user_text),
                assistant_text: persisted_content,
                model_pref: self.model_pref.take(),
                initial_class: self.initial_class.clone(),
                bg_cancel: self.bg_cancel.clone(),
            })
        } else {
            None
        }
    }
}

impl Drop for TurnFinalizer {
    fn drop(&mut self) {
        if !self.finalized {
            tracing::error!(
                turn_id = %self.turn_id,
                conversation_id = %self.conversation_id,
                message_id = %self.message_id,
                mode = ?self.mode,
                "TurnFinalizer dropped without finalize() — emitting fallback StreamError"
            );
            let _ = self.event_tx.try_send(UiEvent::StreamError {
                conversation_id: Some(self.conversation_id),
                message_id: Some(self.message_id),
                turn_id: Some(self.turn_id),
                final_content: None,
                final_reasoning: None,
                error: "internal turn error: generation terminated before finalization".to_owned(),
            });
        }
    }
}

pub(crate) async fn send_cancellable_ui(
    tx: &mpsc::Sender<UiEvent>,
    ev: UiEvent,
    cancel: &CancellationToken,
    shutdown: &CancellationToken,
) -> bool {
    if cancel.is_cancelled() || shutdown.is_cancelled() {
        return false;
    }
    match tx.try_send(ev) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Closed(_)) => false,
        Err(mpsc::error::TrySendError::Full(ev)) => {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => false,
                _ = shutdown.cancelled() => false,
                res = tx.send(ev) => res.is_ok(),
            }
        }
    }
}

pub(crate) async fn send_terminal_ui(
    tx: &mpsc::Sender<UiEvent>,
    ev: UiEvent,
    shutdown: &CancellationToken,
) {
    tokio::select! {
        biased;
        _ = shutdown.cancelled() => {}
        _ = tokio::time::timeout(TERMINAL_UI_SEND_TIMEOUT, tx.send(ev)) => {}
    }
}
