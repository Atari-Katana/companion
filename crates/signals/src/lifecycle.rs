//! Strict Signal finite-state transition guard (§4.14B).
//!
//! 1. Responsibility: Enforces legal state transitions cleanly before SQLite transaction persistence.
//! 2. Why it exists: Guarantees terminal immutability and audit-trail consistency.
//! 3. Architectural boundaries: Pure domain state machine; zero async I/O.
//! 4. Dependencies: `chrono`, `companion-core`, `crate::SignalError`.
//! 5. Relationships: Called by `SignalService` before `SignalRepository::transition_signal_tx`.

use chrono::{DateTime, Utc};
use companion_core::{Signal, SignalKind, SignalSeverity, SignalState};

use crate::error::SignalError;

pub(crate) fn is_entity_dedup_kind(kind_key: &str) -> bool {
    matches!(
        kind_key,
        "task_overdue"
            | "calendar_upcoming"
            | "routine_due"
            | "verification_discrepancy"
            | "agent_action_required"
            | "engine_health"
    )
}

pub(crate) fn same_dismissed_instance(prev: &SignalKind, next: &SignalKind) -> bool {
    match (prev, next) {
        (
            SignalKind::TaskOverdue {
                task_id: a,
                due_at: da,
            },
            SignalKind::TaskOverdue {
                task_id: b,
                due_at: db,
            },
        ) => a == b && da == db,
        (
            SignalKind::CalendarUpcoming {
                event_id: a,
                starts_at: sa,
            },
            SignalKind::CalendarUpcoming {
                event_id: b,
                starts_at: sb,
            },
        ) => a == b && sa == sb,
        (
            SignalKind::RoutineDue {
                routine_id: a,
                scheduled_for: sa,
            },
            SignalKind::RoutineDue {
                routine_id: b,
                scheduled_for: sb,
            },
        ) => a == b && sa == sb,
        _ => false,
    }
}

/// Explicit lifecycle transition request applied to a [`Signal`].
#[derive(Debug, Clone)]
pub enum TransitionAction {
    /// Mark an `Active` signal as `Acknowledged`.
    Acknowledge,
    /// Defer an `Active` signal until `until`.
    Snooze {
        /// Future UTC timestamp at which the signal returns to `Active`.
        until: DateTime<Utc>,
    },
    /// Automatically wake a `Snoozed` signal when `now >= until`.
    WakeFromSnooze,
    /// Escalate an `Acknowledged` (or `Active`) signal strictly upon higher severity.
    Escalate {
        /// New strictly higher severity rank.
        new_severity: SignalSeverity,
    },
    /// Transition an open signal into terminal `Resolved`.
    Resolve {
        /// Optional resolution explanation.
        note: Option<String>,
    },
    /// Transition an open signal into terminal `Dismissed`.
    Dismiss,
    /// Transition an `Active` or `Acknowledged` signal into terminal `Expired`.
    Expire,
}

impl TransitionAction {
    const fn name(&self) -> &'static str {
        match self {
            Self::Acknowledge => "acknowledge",
            Self::Snooze { .. } => "snooze",
            Self::WakeFromSnooze => "wake_from_snooze",
            Self::Escalate { .. } => "escalate",
            Self::Resolve { .. } => "resolve",
            Self::Dismiss => "dismiss",
            Self::Expire => "expire",
        }
    }
}

/// Validates and mutates `signal.state` (and `updated_at`/`severity`/`escalation_count`),
/// returning `(from_state_kind, to_state_kind)` for immutable `signal_events` recording.
pub fn validate_and_apply_transition(
    signal: &mut Signal,
    action: TransitionAction,
    now: DateTime<Utc>,
) -> Result<(&'static str, &'static str), SignalError> {
    let from = signal.state.state_kind();
    let action_name = action.name();

    if signal.state.is_terminal() {
        return Err(SignalError::InvalidTransition {
            from,
            action: action_name,
        });
    }

    match (&signal.state, action) {
        (SignalState::Active, TransitionAction::Acknowledge) => {
            signal.state = SignalState::Acknowledged {
                acknowledged_at: now,
            };
        }
        (SignalState::Active, TransitionAction::Snooze { until }) => {
            if until <= now {
                return Err(SignalError::InvalidInput(
                    "snooze target `until` must be in the future".to_owned(),
                ));
            }
            signal.state = SignalState::Snoozed { until };
        }
        (SignalState::Snoozed { until }, TransitionAction::WakeFromSnooze) => {
            if now < *until {
                return Err(SignalError::InvalidTransition {
                    from,
                    action: action_name,
                });
            }
            signal.state = SignalState::Active;
        }
        (
            SignalState::Acknowledged { .. } | SignalState::Active,
            TransitionAction::Escalate { new_severity },
        ) => {
            if new_severity <= signal.severity {
                return Err(SignalError::InvalidTransition {
                    from,
                    action: action_name,
                });
            }
            signal.severity = new_severity;
            signal.state = SignalState::Active;
            signal.escalation_count = signal.escalation_count.saturating_add(1);
        }
        (SignalState::Snoozed { .. }, TransitionAction::Escalate { new_severity }) => {
            if new_severity <= signal.severity {
                return Err(SignalError::InvalidTransition {
                    from,
                    action: action_name,
                });
            }
            signal.severity = new_severity;
            signal.escalation_count = signal.escalation_count.saturating_add(1);
            if new_severity == SignalSeverity::Critical {
                signal.state = SignalState::Active;
            }
        }
        (
            SignalState::Active | SignalState::Acknowledged { .. } | SignalState::Snoozed { .. },
            TransitionAction::Resolve { note },
        ) => {
            signal.state = SignalState::Resolved {
                resolved_at: now,
                resolution_note: note,
            };
        }
        (
            SignalState::Active | SignalState::Acknowledged { .. } | SignalState::Snoozed { .. },
            TransitionAction::Dismiss,
        ) => {
            signal.state = SignalState::Dismissed { dismissed_at: now };
        }
        (
            SignalState::Active | SignalState::Acknowledged { .. } | SignalState::Snoozed { .. },
            TransitionAction::Expire,
        ) => {
            signal.state = SignalState::Expired { expired_at: now };
        }
        _ => {
            return Err(SignalError::InvalidTransition {
                from,
                action: action_name,
            });
        }
    }

    signal.updated_at = now;
    Ok((from, signal.state.state_kind()))
}
