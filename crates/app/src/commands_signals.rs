//! UI command router and EventBus bridge for the Signals subsystem (§4.14).
//!
//! 1. Responsibility: Dispatches Signal actions/settings, streams `EventBus` domain events into `SignalService`, and pushes `UiEvent::SignalsUpdated`.
//! 2. Why it exists: Keeps `commands.rs` and `runtime.rs` cleanly decomposed below the 500-line ceiling.
//! 3. Architectural boundaries: Background Tokio runtime helpers; never touches GPUI threads.
//! 4. Dependencies: `tokio`, `tokio-util`, `chrono`, `companion-{core,signals,heartbeat,persona,ui}`.
//! 5. Relationships: Invoked from `commands.rs`, `commands_calendar.rs`, `agent_runner.rs`, and `runtime.rs`.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use companion_core::{EventBus, PersonaId, Signal};
use companion_persona::PersonaManager;
use companion_signals::{SignalService, TransitionAction, handle_domain_event};
use companion_ui::{UiCommand, UiEvent};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::commands::CommandContext;
use crate::settings_store::persist_quiet_config;

/// Emits Signals for `persona_id`, per-kind rules, Quiet Hours config, and optional toast.
pub(crate) async fn emit_signals_for_persona(
    signals: &SignalService,
    persona_id: PersonaId,
    event_tx: &mpsc::Sender<UiEvent>,
    toast_signal: Option<Signal>,
) {
    let items = signals
        .list_for_persona(persona_id, true)
        .await
        .unwrap_or_default();
    let rules = signals.list_rules_with_defaults().await.unwrap_or_default();
    let quiet_config = signals.quiet_config();
    let _ = event_tx
        .send(UiEvent::SignalsUpdated {
            signals: items,
            rules,
            quiet_config,
            toast_signal: toast_signal.map(Box::new),
        })
        .await;
}

/// Emits persona-scoped Signals, per-kind rules, Quiet Hours config, and optional toast to GPUI.
pub(crate) async fn emit_signals_state(
    signals: &SignalService,
    persona_mgr: &PersonaManager,
    event_tx: &mpsc::Sender<UiEvent>,
    toast_signal: Option<Signal>,
) {
    let pid = persona_mgr.active_snapshot().persona.id;
    emit_signals_for_persona(signals, pid, event_tx, toast_signal).await;
}

/// Dispatches Signal UI commands cleanly through [`SignalService`].
pub(crate) async fn handle_signal_command(cmd: UiCommand, ctx: &CommandContext) {
    let mut toast: Option<Signal> = None;
    let res: Result<(), String> = match cmd {
        UiCommand::AcknowledgeSignal { signal_id } => ctx
            .signals
            .transition(
                signal_id,
                TransitionAction::Acknowledge,
                "user",
                "acknowledged in UI",
            )
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        UiCommand::SnoozeSignal {
            signal_id,
            until_rfc3339,
        } => match parse_utc(&until_rfc3339) {
            Ok(until) => ctx
                .signals
                .transition(
                    signal_id,
                    TransitionAction::Snooze { until },
                    "user",
                    "snoozed in UI",
                )
                .await
                .map(|_| ())
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        },
        UiCommand::ResolveSignal { signal_id, note } => ctx
            .signals
            .transition(
                signal_id,
                TransitionAction::Resolve { note },
                "user",
                "resolved in UI",
            )
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        UiCommand::DismissSignal { signal_id } => ctx
            .signals
            .transition(
                signal_id,
                TransitionAction::Dismiss,
                "user",
                "dismissed in UI",
            )
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        UiCommand::SetFocusMode(enabled) => {
            let mut q = ctx.signals.quiet_config();
            q.focus_mode = enabled;
            ctx.signals.update_quiet_config(q.clone());
            persist_quiet_config(&ctx.repo, &q).await;
            Ok(())
        }
        UiCommand::UpdateSignalRule(rule) => ctx
            .signals
            .upsert_rule(&rule)
            .await
            .map_err(|e| e.to_string()),
        UiCommand::UpdateQuietHours(cfg) => {
            ctx.signals.update_quiet_config(cfg.clone());
            persist_quiet_config(&ctx.repo, &cfg).await;
            Ok(())
        }
        UiCommand::RefreshSignals => Ok(()),
        _ => return,
    };

    if let Err(err) = res {
        let _ = ctx
            .event_tx
            .send(UiEvent::StreamError {
                conversation_id: None,
                message_id: None,
                turn_id: None,
                final_content: None,
                final_reasoning: None,
                error: format!("signal action failed: {err}"),
            })
            .await;
    } else {
        if toast.is_none() {
            // Preserve state consistency via regular refresh.
            toast = None;
        }
        emit_signals_state(&ctx.signals, &ctx.persona_mgr, &ctx.event_tx, toast).await;
    }
}

/// Spawns a background EventBus listener mapping domain events into deduplicated Signals.
pub(crate) fn spawn_signal_event_listener(
    event_bus: EventBus,
    signals: SignalService,
    persona_mgr: Arc<PersonaManager>,
    event_tx: mpsc::Sender<UiEvent>,
    shutdown: CancellationToken,
) {
    let mut rx = event_bus.subscribe();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => break,
                ev_res = rx.recv() => {
                    match ev_res {
                        Ok(ev) => {
                            let snap = persona_mgr.active_snapshot();
                            let pad = Some((
                                snap.persona.id,
                                snap.emotion_inspector.pad[1],
                                snap.emotion_inspector.pad[0],
                            ));
                            match handle_domain_event(&signals, ev, pad).await {
                                Ok(Some(out)) => {
                                    let toast = if out.should_toast { out.signal } else { None };
                                    emit_signals_state(&signals, &persona_mgr, &event_tx, toast).await;
                                }
                                Ok(None) => {}
                                Err(err) => {
                                    tracing::warn!(%err, "failed to process domain event into signal");
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                            tracing::warn!(skipped, "signal EventBus listener lagged; reconciling");
                            let snap = persona_mgr.active_snapshot();
                            let pad = Some((
                                snap.persona.id,
                                snap.emotion_inspector.pad[1],
                                snap.emotion_inspector.pad[0],
                            ));
                            let _ = signals.evaluate_tick(Utc::now(), pad).await;
                            emit_signals_state(&signals, &persona_mgr, &event_tx, None).await;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });
}

fn parse_utc(raw: &str) -> Result<DateTime<Utc>, String> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| format!("invalid RFC 3339 timestamp '{raw}': {e}"))
}
