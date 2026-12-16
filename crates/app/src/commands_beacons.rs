//! UI command router and EventBus bridge for the Attention Beacons subsystem (§4.14).
//!
//! 1. Responsibility: Dispatches Beacon actions/settings, streams `EventBus` domain events into `BeaconService`, and pushes `UiEvent::BeaconsUpdated`.
//! 2. Why it exists: Keeps `commands.rs` and `runtime.rs` cleanly decomposed below the 500-line ceiling.
//! 3. Architectural boundaries: Background Tokio runtime helpers; never touches GPUI threads.
//! 4. Dependencies: `tokio`, `tokio-util`, `chrono`, `companion-{core,beacons,heartbeat,persona,ui}`.
//! 5. Relationships: Invoked from `commands.rs`, `commands_calendar.rs`, `agent_runner.rs`, and `runtime.rs`.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use companion_beacons::{BeaconService, TransitionAction, handle_domain_event};
use companion_core::{Beacon, EventBus, PersonaId};
use companion_persona::PersonaManager;
use companion_ui::{UiCommand, UiEvent};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::commands::CommandContext;
use crate::settings_store::persist_quiet_config;

/// Emits Attention Beacons for `persona_id`, per-kind rules, Quiet Hours config, and optional toast.
pub(crate) async fn emit_beacons_for_persona(
    beacons: &BeaconService,
    persona_id: PersonaId,
    event_tx: &mpsc::Sender<UiEvent>,
    toast_beacon: Option<Beacon>,
) {
    let items = beacons
        .list_for_persona(persona_id, true)
        .await
        .unwrap_or_default();
    let rules = beacons.list_rules_with_defaults().await.unwrap_or_default();
    let quiet_config = beacons.quiet_config();
    let _ = event_tx
        .send(UiEvent::BeaconsUpdated {
            beacons: items,
            rules,
            quiet_config,
            toast_beacon: toast_beacon.map(Box::new),
        })
        .await;
}

/// Emits persona-scoped Attention Beacons, per-kind rules, Quiet Hours config, and optional toast to GPUI.
pub(crate) async fn emit_beacons_state(
    beacons: &BeaconService,
    persona_mgr: &PersonaManager,
    event_tx: &mpsc::Sender<UiEvent>,
    toast_beacon: Option<Beacon>,
) {
    let pid = persona_mgr.active_snapshot().persona.id;
    emit_beacons_for_persona(beacons, pid, event_tx, toast_beacon).await;
}

/// Dispatches Beacon UI commands cleanly through [`BeaconService`].
pub(crate) async fn handle_beacon_command(cmd: UiCommand, ctx: &CommandContext) {
    let mut toast: Option<Beacon> = None;
    let res: Result<(), String> = match cmd {
        UiCommand::AcknowledgeBeacon { beacon_id } => ctx
            .beacons
            .transition(
                beacon_id,
                TransitionAction::Acknowledge,
                "user",
                "acknowledged in UI",
            )
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        UiCommand::SnoozeBeacon {
            beacon_id,
            until_rfc3339,
        } => match parse_utc(&until_rfc3339) {
            Ok(until) => ctx
                .beacons
                .transition(
                    beacon_id,
                    TransitionAction::Snooze { until },
                    "user",
                    "snoozed in UI",
                )
                .await
                .map(|_| ())
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        },
        UiCommand::ResolveBeacon { beacon_id, note } => ctx
            .beacons
            .transition(
                beacon_id,
                TransitionAction::Resolve { note },
                "user",
                "resolved in UI",
            )
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        UiCommand::DismissBeacon { beacon_id } => ctx
            .beacons
            .transition(
                beacon_id,
                TransitionAction::Dismiss,
                "user",
                "dismissed in UI",
            )
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        UiCommand::SetFocusMode(enabled) => {
            let mut q = ctx.beacons.quiet_config();
            q.focus_mode = enabled;
            ctx.beacons.update_quiet_config(q.clone());
            persist_quiet_config(&ctx.repo, &q).await;
            Ok(())
        }
        UiCommand::UpdateBeaconRule(rule) => ctx
            .beacons
            .upsert_rule(&rule)
            .await
            .map_err(|e| e.to_string()),
        UiCommand::UpdateQuietHours(cfg) => {
            ctx.beacons.update_quiet_config(cfg.clone());
            persist_quiet_config(&ctx.repo, &cfg).await;
            Ok(())
        }
        UiCommand::RefreshBeacons => Ok(()),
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
                error: format!("beacon action failed: {err}"),
            })
            .await;
    } else {
        if toast.is_none() {
            // Preserve state consistency via regular refresh.
            toast = None;
        }
        emit_beacons_state(&ctx.beacons, &ctx.persona_mgr, &ctx.event_tx, toast).await;
    }
}

/// Spawns a background EventBus listener mapping domain events into deduplicated Attention Beacons.
pub(crate) fn spawn_beacon_event_listener(
    event_bus: EventBus,
    beacons: BeaconService,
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
                            match handle_domain_event(&beacons, ev, pad).await {
                                Ok(Some(out)) => {
                                    let toast = if out.should_toast { out.beacon } else { None };
                                    emit_beacons_state(&beacons, &persona_mgr, &event_tx, toast).await;
                                }
                                Ok(None) => {}
                                Err(err) => {
                                    tracing::warn!(%err, "failed to process domain event into beacon");
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                            tracing::warn!(skipped, "beacon EventBus listener lagged; reconciling");
                            let snap = persona_mgr.active_snapshot();
                            let pad = Some((
                                snap.persona.id,
                                snap.emotion_inspector.pad[1],
                                snap.emotion_inspector.pad[0],
                            ));
                            let _ = beacons.evaluate_tick(Utc::now(), pad).await;
                            emit_beacons_state(&beacons, &persona_mgr, &event_tx, None).await;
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
