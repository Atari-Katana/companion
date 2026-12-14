//! Strict Attention Beacon finite-state transition guard (§4.14B).
//!
//! 1. Responsibility: Enforces legal state transitions cleanly before SQLite transaction persistence.
//! 2. Why it exists: Guarantees terminal immutability and audit-trail consistency.
//! 3. Architectural boundaries: Pure domain state machine; zero async I/O.
//! 4. Dependencies: `chrono`, `dreadnought-core`, `crate::BeaconError`.
//! 5. Relationships: Called by `BeaconService` before `BeaconRepository::transition_beacon_tx`.

use chrono::{DateTime, Utc};
use dreadnought_core::{Beacon, BeaconSeverity, BeaconState};

use crate::error::BeaconError;

/// Explicit lifecycle transition request applied to a [`Beacon`].
#[derive(Debug, Clone)]
pub enum TransitionAction {
    /// Mark an `Active` beacon as `Acknowledged`.
    Acknowledge,
    /// Defer an `Active` beacon until `until`.
    Snooze {
        /// Future UTC timestamp at which the beacon returns to `Active`.
        until: DateTime<Utc>,
    },
    /// Automatically wake a `Snoozed` beacon when `now >= until`.
    WakeFromSnooze,
    /// Escalate an `Acknowledged` (or `Active`) beacon strictly upon higher severity.
    Escalate {
        /// New strictly higher severity rank.
        new_severity: BeaconSeverity,
    },
    /// Transition an open beacon into terminal `Resolved`.
    Resolve {
        /// Optional resolution explanation.
        note: Option<String>,
    },
    /// Transition an open beacon into terminal `Dismissed`.
    Dismiss,
    /// Transition an `Active` or `Acknowledged` beacon into terminal `Expired`.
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

/// Validates and mutates `beacon.state` (and `updated_at`/`severity`/`escalation_count`),
/// returning `(from_state_kind, to_state_kind)` for immutable `beacon_events` recording.
pub fn validate_and_apply_transition(
    beacon: &mut Beacon,
    action: TransitionAction,
    now: DateTime<Utc>,
) -> Result<(&'static str, &'static str), BeaconError> {
    let from = beacon.state.state_kind();
    let action_name = action.name();

    if beacon.state.is_terminal() {
        return Err(BeaconError::InvalidTransition {
            from,
            action: action_name,
        });
    }

    match (&beacon.state, action) {
        (BeaconState::Active, TransitionAction::Acknowledge) => {
            beacon.state = BeaconState::Acknowledged {
                acknowledged_at: now,
            };
        }
        (BeaconState::Active, TransitionAction::Snooze { until }) => {
            if until <= now {
                return Err(BeaconError::InvalidInput(
                    "snooze target `until` must be in the future".to_owned(),
                ));
            }
            beacon.state = BeaconState::Snoozed { until };
        }
        (BeaconState::Snoozed { until }, TransitionAction::WakeFromSnooze) => {
            if now < *until {
                return Err(BeaconError::InvalidTransition {
                    from,
                    action: action_name,
                });
            }
            beacon.state = BeaconState::Active;
        }
        (
            BeaconState::Acknowledged { .. } | BeaconState::Active,
            TransitionAction::Escalate { new_severity },
        ) => {
            if new_severity <= beacon.severity {
                return Err(BeaconError::InvalidTransition {
                    from,
                    action: action_name,
                });
            }
            beacon.severity = new_severity;
            beacon.state = BeaconState::Active;
            beacon.escalation_count = beacon.escalation_count.saturating_add(1);
        }
        (
            BeaconState::Active | BeaconState::Acknowledged { .. } | BeaconState::Snoozed { .. },
            TransitionAction::Resolve { note },
        ) => {
            beacon.state = BeaconState::Resolved {
                resolved_at: now,
                resolution_note: note,
            };
        }
        (
            BeaconState::Active | BeaconState::Acknowledged { .. } | BeaconState::Snoozed { .. },
            TransitionAction::Dismiss,
        ) => {
            beacon.state = BeaconState::Dismissed { dismissed_at: now };
        }
        (BeaconState::Active | BeaconState::Acknowledged { .. }, TransitionAction::Expire) => {
            beacon.state = BeaconState::Expired { expired_at: now };
        }
        _ => {
            return Err(BeaconError::InvalidTransition {
                from,
                action: action_name,
            });
        }
    }

    beacon.updated_at = now;
    Ok((from, beacon.state.state_kind()))
}
