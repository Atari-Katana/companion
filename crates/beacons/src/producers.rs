//! EventBus -> Attention Beacon producers translating domain events into deduplicated beacons.
//!
//! 1. Responsibility: Maps `DomainEvent` variants across 9 subsystems into typed `BeaconDraft` signals.
//! 2. Why it exists: Decouples engine, verification, emotion, memory, library, calendar, and agents from beacon math.
//! 3. Architectural boundaries: Service event adapter; feeds `BeaconService::emit_or_update`.
//! 4. Dependencies: `chrono`, `companion-core`, `crate::engine`.
//! 5. Relationships: Driven by the runtime `EventBus` listener spawned in `crates/app/src/runtime.rs`.

use chrono::{Duration, Utc};
use companion_core::{
    BeaconKind, BeaconScope, BeaconSeverity, DomainEvent, EngineHealthState, PersonaId, SourceRef,
};

use crate::engine::{BeaconDraft, BeaconService, EmitOutcome};
use crate::error::BeaconError;

/// Translates a [`DomainEvent`] into an Attention Beacon if applicable.
pub async fn handle_domain_event(
    service: &BeaconService,
    event: DomainEvent,
    active_pad: Option<(PersonaId, f32, f32)>,
) -> Result<Option<EmitOutcome>, BeaconError> {
    let now = Utc::now();
    let draft = match event {
        DomainEvent::EngineHealthChanged {
            state,
            latency_ms,
            error_summary,
            ..
        } => {
            if state == EngineHealthState::Healthy {
                if let Some(open) = service
                    .repo
                    .find_open_by_scope_and_dedup_key(BeaconScope::Global, "engine:health:status")
                    .await?
                {
                    let resolved = service
                        .transition(
                            open.id,
                            crate::lifecycle::TransitionAction::Resolve {
                                note: Some("engine recovered to healthy".to_owned()),
                            },
                            "system:event_bus",
                            "engine recovered",
                        )
                        .await?;
                    return Ok(Some(EmitOutcome {
                        beacon: Some(resolved),
                        should_toast: false,
                    }));
                }
                return Ok(None);
            }
            let (sev, status) = match state {
                EngineHealthState::Unreachable => (BeaconSeverity::Critical, "unreachable"),
                EngineHealthState::Unavailable => (BeaconSeverity::Urgent, "unavailable"),
                EngineHealthState::Unknown => (BeaconSeverity::Advisory, "unknown"),
                EngineHealthState::Healthy => (BeaconSeverity::Ambient, "healthy"),
            };
            BeaconDraft {
                scope: BeaconScope::Global,
                kind: BeaconKind::EngineHealth {
                    status: status.to_owned(),
                    latency_ms,
                    error_summary: error_summary.clone(),
                },
                severity: sev,
                dedup_key: "engine:health:status".to_owned(),
                title: format!("Dreadnought inference {status}"),
                summary: error_summary
                    .unwrap_or_else(|| format!("Engine probe reported state `{status}`.")),
                source_ref: SourceRef::EngineSettings,
                expires_at: Some(now + Duration::minutes(15)),
                inject_override: None,
            }
        }
        DomainEvent::VerificationCompleted {
            message_id,
            discrepancy_count,
        } => {
            if discrepancy_count == 0 {
                return Ok(None);
            }
            BeaconDraft {
                scope: BeaconScope::Global,
                kind: BeaconKind::VerificationDiscrepancy {
                    message_id,
                    discrepancy_count,
                },
                severity: if discrepancy_count >= 2 {
                    BeaconSeverity::Actionable
                } else {
                    BeaconSeverity::Advisory
                },
                dedup_key: format!("verify:discrepancy:{message_id}"),
                title: format!("CoV flagged {discrepancy_count} discrepancy(s)"),
                summary: "Independent Chain of Verification found unsupported claims or contradictions; inspect the verification box.".to_owned(),
                source_ref: SourceRef::None,
                expires_at: Some(now + Duration::hours(6)),
                inject_override: None,
            }
        }
        DomainEvent::LibraryFilesDetected {
            count,
            paths_preview,
        } => {
            if count == 0 {
                return Ok(None);
            }
            let preview = paths_preview.join(", ");
            BeaconDraft {
                scope: BeaconScope::Global,
                kind: BeaconKind::LibraryNewFiles {
                    count,
                    paths_preview,
                },
                severity: BeaconSeverity::Actionable,
                dedup_key: "library:new_files:pending".to_owned(),
                title: format!("{count} new library file(s) ready"),
                summary: format!("Pending review in ~/library: {preview}"),
                source_ref: SourceRef::LibraryPanel,
                expires_at: Some(now + Duration::hours(24)),
                inject_override: None,
            }
        }
        DomainEvent::EmotionUpdated {
            persona_id,
            dominant_emotion,
            delta_magnitude,
        } => {
            if delta_magnitude < 0.25 {
                return Ok(None);
            }
            BeaconDraft {
                scope: BeaconScope::Persona(persona_id),
                kind: BeaconKind::EmotionShift {
                    persona_id,
                    dominant_emotion: dominant_emotion.clone(),
                    delta_magnitude,
                },
                severity: BeaconSeverity::Ambient,
                dedup_key: format!("emotion:shift:{persona_id}"),
                title: format!("Mood shifted toward {dominant_emotion}"),
                summary: format!(
                    "Affective coordinates moved by {delta_magnitude:.2} toward {dominant_emotion}."
                ),
                source_ref: SourceRef::EmotionInspector(persona_id),
                expires_at: Some(now + Duration::minutes(45)),
                inject_override: None,
            }
        }
        DomainEvent::MemoryConsolidated {
            persona_id,
            merged_count,
            status,
        } => {
            if merged_count == 0 {
                return Ok(None);
            }
            BeaconDraft {
                scope: BeaconScope::Persona(persona_id),
                kind: BeaconKind::MemoryConsolidation {
                    persona_id,
                    merged_count,
                    status: status.clone(),
                },
                severity: BeaconSeverity::Ambient,
                dedup_key: format!("memory:consolidate:{persona_id}"),
                title: format!("Consolidated {merged_count} memory item(s)"),
                summary: status,
                source_ref: SourceRef::EmotionInspector(persona_id),
                expires_at: Some(now + Duration::hours(2)),
                inject_override: None,
            }
        }
        DomainEvent::CalendarReminderDue {
            event_id,
            task_id,
            title,
            remind_at,
        } => BeaconDraft {
            scope: BeaconScope::Global,
            kind: if let Some(eid) = event_id {
                BeaconKind::CalendarUpcoming {
                    event_id: eid,
                    starts_at: remind_at,
                }
            } else {
                BeaconKind::Custom {
                    category: "reminder".to_owned(),
                    metadata_json: serde_json::json!({ "task_id": task_id, "remind_at": remind_at }),
                }
            },
            severity: BeaconSeverity::Urgent,
            dedup_key: format!(
                "calendar:reminder:{}:{}:{}",
                event_id.map_or_else(|| "none".to_owned(), |e| e.to_string()),
                task_id.map_or_else(|| "none".to_owned(), |t| t.to_string()),
                remind_at.timestamp()
            ),
            title: format!("Reminder: {title}"),
            summary: format!("Scheduled reminder triggered for `{title}`."),
            source_ref: event_id
                .map(SourceRef::CalendarEvent)
                .or_else(|| task_id.map(SourceRef::Task))
                .unwrap_or(SourceRef::None),
            expires_at: Some(now + Duration::hours(6)),
            inject_override: None,
        },
        DomainEvent::TaskOverdueDetected {
            task_id,
            title,
            due_at,
        } => BeaconDraft {
            scope: BeaconScope::Global,
            kind: BeaconKind::TaskOverdue { task_id, due_at },
            severity: BeaconSeverity::Actionable,
            dedup_key: format!("task:overdue:{task_id}"),
            title: format!("Task overdue: {title}"),
            summary: format!("Task `{title}` was due at {}.", due_at.to_rfc3339()),
            source_ref: SourceRef::Task(task_id),
            expires_at: None,
            inject_override: None,
        },
        DomainEvent::RoutineDue {
            routine_id,
            title,
            scheduled_for,
        } => BeaconDraft {
            scope: BeaconScope::Global,
            kind: BeaconKind::RoutineDue {
                routine_id,
                scheduled_for,
            },
            severity: BeaconSeverity::Advisory,
            dedup_key: format!("routine:due:{routine_id}:{}", scheduled_for.timestamp()),
            title: format!("Routine materialized: {title}"),
            summary: format!(
                "Routine `{title}` created occurrence for {}.",
                scheduled_for.to_rfc3339()
            ),
            source_ref: SourceRef::Routine(routine_id),
            expires_at: Some(now + Duration::hours(12)),
            inject_override: None,
        },
        DomainEvent::AgentActionRequired {
            agent_name,
            run_id,
            reason,
        } => BeaconDraft {
            scope: BeaconScope::Global,
            kind: BeaconKind::AgentActionRequired {
                agent_name: agent_name.clone(),
                run_id: run_id.clone(),
                reason: reason.clone(),
            },
            severity: BeaconSeverity::Urgent,
            dedup_key: format!("agent:action:{agent_name}:{run_id}"),
            title: format!("Agent attention: {agent_name}"),
            summary: reason,
            source_ref: SourceRef::None,
            expires_at: Some(now + Duration::hours(6)),
            inject_override: None,
        },
        DomainEvent::ProgressFailed {
            operation_id,
            label,
            error,
        } => BeaconDraft {
            scope: BeaconScope::Global,
            kind: BeaconKind::Custom {
                category: "operation_failed".to_owned(),
                metadata_json: serde_json::json!({ "operation_id": operation_id.to_string(), "error": error }),
            },
            severity: BeaconSeverity::Urgent,
            dedup_key: format!("progress:failed:{operation_id}"),
            title: format!("Operation failed: {label}"),
            summary: error,
            source_ref: SourceRef::None,
            expires_at: Some(now + Duration::hours(2)),
            inject_override: None,
        },
        DomainEvent::ConversationUpdated { .. }
        | DomainEvent::PersonaSwitched { .. }
        | DomainEvent::BeaconUpdated { .. }
        | DomainEvent::AutotuneCycleCompleted { .. } => return Ok(None),
    };

    service
        .emit_or_update(draft, "system:event_bus", active_pad)
        .await
        .map(Some)
}
