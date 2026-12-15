//! Deterministic SalienceScore calculation for Attention Beacons (§4.14A).
//!
//! 1. Responsibility: Scores beacons in `[0.0, 1.0]` using severity, deadlines/decay, dismiss affinity, and PAD mood.
//! 2. Why it exists: Ranks drawer cards and context-injected beacons consistently without opaque LLM guessing.
//! 3. Architectural boundaries: Pure stateless math function; zero SQLite or UI coupling.
//! 4. Dependencies: `chrono`, `companion-core`.
//! 5. Relationships: Called during creation, dedup updates, and periodic heartbeat evaluation in `engine.rs`.

use chrono::{DateTime, Utc};
use companion_core::{BeaconKind, BeaconScope, BeaconSeverity, PersonaId, SalienceScore};

/// Inputs supplied to [`compute_salience`].
#[derive(Debug, Clone)]
pub struct SalienceInput<'a> {
    /// Scope ownership (`Global` or `Persona(id)`).
    pub scope: BeaconScope,
    /// Structured kind bearing optional deadline timestamps.
    pub kind: &'a BeaconKind,
    /// Current beacon severity.
    pub severity: BeaconSeverity,
    /// Creation timestamp (used for stale ambient/advisory decay).
    pub created_at: DateTime<Utc>,
    /// Evaluation timestamp.
    pub now: DateTime<Utc>,
    /// Historical `[0.0, 1.0]` dismiss ratio for this `kind_key`.
    pub dismiss_ratio: f32,
    /// Optional `[arousal, pleasure]` of the scoped persona (applied only if persona-scoped and `< Urgent`).
    pub persona_pad: Option<(f32, f32)>,
}

/// Deterministically computes a bounded [`SalienceScore`] in `[0.0, 1.0]`.
#[must_use]
pub fn compute_salience(input: &SalienceInput<'_>) -> SalienceScore {
    let base = match input.severity {
        BeaconSeverity::Ambient => 0.15_f32,
        BeaconSeverity::Advisory => 0.35_f32,
        BeaconSeverity::Actionable => 0.60_f32,
        BeaconSeverity::Urgent => 0.82_f32,
        BeaconSeverity::Critical => 0.96_f32,
    };

    let mut score =
        base + urgency_adjustment(input.kind, input.severity, input.created_at, input.now);

    let ops = companion_core::tuning::current_tuning().operations.clone();
    if input.severity != BeaconSeverity::Critical {
        let weight = (ops.beacons_dismiss_penalty_weight as f32).clamp(0.0, 0.8);
        let affinity_mult =
            (1.0_f32 - weight * input.dismiss_ratio.clamp(0.0, 1.0)).clamp(0.2, 1.0);
        score *= affinity_mult;
    }

    if matches!(input.scope, BeaconScope::Persona(_))
        && input.severity < BeaconSeverity::Urgent
        && let Some((arousal, pleasure)) = input.persona_pad
    {
        let scale = (ops.beacons_mood_influence_scale as f32).clamp(0.0, 0.25);
        let mood_delta = ((arousal * 0.6 - pleasure * 0.4) * scale).clamp(-scale, scale);
        score += mood_delta;
    }

    let floor = if matches!(
        input.severity,
        BeaconSeverity::Ambient | BeaconSeverity::Advisory
    ) {
        0.05_f32
    } else {
        0.0_f32
    };
    SalienceScore::new(score.max(floor))
}

/// Convenience helper computing salience with optional active persona PAD matching.
#[must_use]
pub(crate) fn score_beacon_salience(
    scope: BeaconScope,
    kind: &BeaconKind,
    severity: BeaconSeverity,
    created_at: DateTime<Utc>,
    now: DateTime<Utc>,
    dismiss_ratio: f32,
    active_pad: Option<(PersonaId, f32, f32)>,
) -> SalienceScore {
    let persona_pad = match (scope, active_pad) {
        (BeaconScope::Persona(target), Some((pid, arousal, pleasure))) if target == pid => {
            Some((arousal, pleasure))
        }
        _ => None,
    };
    compute_salience(&SalienceInput {
        scope,
        kind,
        severity,
        created_at,
        now,
        dismiss_ratio,
        persona_pad,
    })
}

fn urgency_adjustment(
    kind: &BeaconKind,
    severity: BeaconSeverity,
    created_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> f32 {
    let deadline = match kind {
        BeaconKind::CalendarUpcoming { starts_at, .. } => Some(*starts_at),
        BeaconKind::TaskOverdue { due_at, .. } => Some(*due_at),
        BeaconKind::RoutineDue { scheduled_for, .. } => Some(*scheduled_for),
        _ => None,
    };

    if let Some(target) = deadline {
        let mins_until = target.signed_duration_since(now).num_minutes();
        return if mins_until <= 0 {
            let overdue_hours = (-mins_until as f32 / 60.0).min(24.0);
            (0.12 + 0.06 * (overdue_hours / 24.0)).min(0.18)
        } else if mins_until <= 60 {
            0.15 * (1.0 - (mins_until as f32 / 60.0))
        } else {
            0.0
        };
    }

    if matches!(severity, BeaconSeverity::Ambient | BeaconSeverity::Advisory) {
        let age_mins = now.signed_duration_since(created_at).num_minutes().max(0);
        if age_mins > 15 {
            let excess = ((age_mins - 15) as f32 / 60.0).min(1.0);
            return -0.15 * excess;
        }
    }

    0.0
}
