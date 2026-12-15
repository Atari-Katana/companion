//! Domain types for the Attention Beacons proactive signaling subsystem (§4.14).
//!
//! 1. Responsibility: Defines `Beacon`, `BeaconScope`, `BeaconKind`, `BeaconSeverity`, `BeaconState`, `SalienceScore`, `SourceRef`, `BeaconEvent`, `BeaconRule`, and `QuietHoursConfig`.
//! 2. Why it exists: Gives `storage`, `beacons`, `context`, `agents`, `app`, and `ui` a pure strongly typed contract.
//! 3. Architectural boundaries: Domain Core value types; zero SQLite, UI, HTTP, or Rig dependencies.
//! 4. Dependencies: `chrono`, `serde`, `serde_json`, `crate::ids::*`.
//! 5. Relationships: Persisted by `BeaconRepository` (`crates/storage`), orchestrated by `crates/beacons`, rendered in `crates/ui/src/beacons/`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{BeaconId, ConversationId, EventId, MessageId, PersonaId, RoutineId, TaskId};

/// Scope ownership enforcing strict per-persona beacon isolation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BeaconScope {
    /// Visible and context-eligible across all personas.
    Global,
    /// Strictly isolated to `persona_id`; never leaked across switches.
    Persona(PersonaId),
}

impl BeaconScope {
    /// Canonical SQLite index partition key (`"global"` or `"persona:<uuid>"`).
    #[must_use]
    pub fn scope_key(self) -> String {
        match self {
            Self::Global => "global".to_owned(),
            Self::Persona(id) => format!("persona:{id}"),
        }
    }

    /// Parses canonical scope key string (`"global"` or `"persona:<uuid>"`).
    #[must_use]
    pub fn from_scope_key(raw: &str) -> Option<Self> {
        if raw == "global" {
            return Some(Self::Global);
        }
        raw.strip_prefix("persona:")
            .and_then(|id| id.parse::<PersonaId>().ok())
            .map(Self::Persona)
    }

    /// Returns `true` when this beacon belongs to `active_persona` or is `Global`.
    #[must_use]
    pub fn visible_to(self, active_persona: PersonaId) -> bool {
        match self {
            Self::Global => true,
            Self::Persona(id) => id == active_persona,
        }
    }
}

/// Typed source payload distinguishing all 10 Attention Beacon origins (§4.14A).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BeaconKind {
    /// Upcoming scheduled calendar event warning/escalation.
    CalendarUpcoming {
        /// Associated calendar event ID.
        event_id: EventId,
        /// Scheduled start timestamp.
        starts_at: DateTime<Utc>,
    },
    /// Overdue unfinished task reminder.
    TaskOverdue {
        /// Associated task ID.
        task_id: TaskId,
        /// Original due timestamp.
        due_at: DateTime<Utc>,
    },
    /// Recurring routine occurrence due.
    RoutineDue {
        /// Associated routine ID.
        routine_id: RoutineId,
        /// Occurrence scheduled timestamp.
        scheduled_for: DateTime<Utc>,
    },
    /// Newly stabilized `~/library` files awaiting user decision.
    LibraryNewFiles {
        /// Count of new promptable files.
        count: usize,
        /// Short relative path preview list.
        paths_preview: Vec<String>,
    },
    /// Significant affective shift detected on a persona.
    EmotionShift {
        /// Persona whose emotional state shifted.
        persona_id: PersonaId,
        /// Dominant English emotion label.
        dominant_emotion: String,
        /// Euclidean PAD movement magnitude.
        delta_magnitude: f32,
    },
    /// Completed memory consolidation cycle summary.
    MemoryConsolidation {
        /// Consolidated persona scope.
        persona_id: PersonaId,
        /// Count of merged/promoted entries.
        merged_count: usize,
        /// Summary status text.
        status: String,
    },
    /// Chain of Verification detected unsupported claims or contradictions.
    VerificationDiscrepancy {
        /// Assistant message containing flagged verification discrepancies.
        message_id: MessageId,
        /// Total discrepancy count.
        discrepancy_count: usize,
    },
    /// Rig agent execution requiring explicit operator attention or review.
    AgentActionRequired {
        /// Agent profile name.
        agent_name: String,
        /// Execution run identifier.
        run_id: String,
        /// Human-readable attention reason.
        reason: String,
    },
    /// Dreadnought inference engine reachability or degraded latency alert.
    EngineHealth {
        /// Reported health label (`healthy`, `unavailable`, `unreachable`).
        status: String,
        /// Probe round-trip latency in milliseconds, if reachable.
        latency_ms: Option<u64>,
        /// Diagnostic error summary.
        error_summary: Option<String>,
    },
    /// Extensible or Rig-agent-created custom attention signal.
    Custom {
        /// Category slug.
        category: String,
        /// Structured metadata payload.
        metadata_json: Value,
    },
}

impl BeaconKind {
    /// Stable rule lookup key matching §4.14 `beacon_rules.kind_key`.
    #[must_use]
    pub const fn kind_key(&self) -> &'static str {
        match self {
            Self::CalendarUpcoming { .. } => "calendar_upcoming",
            Self::TaskOverdue { .. } => "task_overdue",
            Self::RoutineDue { .. } => "routine_due",
            Self::LibraryNewFiles { .. } => "library_new_files",
            Self::EmotionShift { .. } => "emotion_shift",
            Self::MemoryConsolidation { .. } => "memory_consolidation",
            Self::VerificationDiscrepancy { .. } => "verification_discrepancy",
            Self::AgentActionRequired { .. } => "agent_action_required",
            Self::EngineHealth { .. } => "engine_health",
            Self::Custom { .. } => "custom",
        }
    }
}

/// Ordered severity classification (`Ambient = 0` .. `Critical = 4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BeaconSeverity {
    /// Low-noise background signal (never pulses or toasts).
    Ambient = 0,
    /// Helpful advisory update.
    Advisory = 1,
    /// Item warranting timely user action.
    Actionable = 2,
    /// Time-sensitive warning (toasts unless suppressed by Focus/Quiet Hours).
    Urgent = 3,
    /// Critical failure or immediate deadline (always surfaces visually).
    Critical = 4,
}

impl BeaconSeverity {
    /// Integer rank (`0..=4`) stored in SQLite for fast comparison.
    #[must_use]
    pub const fn as_i64(self) -> i64 {
        self as i64
    }

    /// Parses integer rank (`0..=4`).
    #[must_use]
    pub const fn from_i64(val: i64) -> Self {
        match val {
            1 => Self::Advisory,
            2 => Self::Actionable,
            3 => Self::Urgent,
            4 => Self::Critical,
            _ => Self::Ambient,
        }
    }

    /// Parses lowercase string label.
    #[must_use]
    pub fn from_label(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ambient" => Some(Self::Ambient),
            "advisory" => Some(Self::Advisory),
            "actionable" => Some(Self::Actionable),
            "urgent" => Some(Self::Urgent),
            "critical" => Some(Self::Critical),
            _ => None,
        }
    }

    /// Human-readable uppercase-initial label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ambient => "Ambient",
            Self::Advisory => "Advisory",
            Self::Actionable => "Actionable",
            Self::Urgent => "Urgent",
            Self::Critical => "Critical",
        }
    }
}

/// Strict beacon lifecycle state (§4.14B).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BeaconState {
    /// Currently active and eligible for Rail/Drawer/context injection.
    Active,
    /// Seen by user; re-opens only upon strict severity escalation.
    Acknowledged {
        /// Acknowledgement UTC timestamp.
        acknowledged_at: DateTime<Utc>,
    },
    /// Deferred until `until`; wakes back to `Active` automatically when due.
    Snoozed {
        /// Target wake UTC timestamp.
        until: DateTime<Utc>,
    },
    /// Terminal completion state.
    Resolved {
        /// Resolution UTC timestamp.
        resolved_at: DateTime<Utc>,
        /// Optional resolution explanation.
        resolution_note: Option<String>,
    },
    /// Terminal explicit dismissal by user.
    Dismissed {
        /// Dismissal UTC timestamp.
        dismissed_at: DateTime<Utc>,
    },
    /// Terminal automatic TTL expiration.
    Expired {
        /// Expiration UTC timestamp.
        expired_at: DateTime<Utc>,
    },
}

impl BeaconState {
    /// Canonical lowercase discriminator string stored in SQLite `state_kind`.
    #[must_use]
    pub const fn state_kind(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Acknowledged { .. } => "acknowledged",
            Self::Snoozed { .. } => "snoozed",
            Self::Resolved { .. } => "resolved",
            Self::Dismissed { .. } => "dismissed",
            Self::Expired { .. } => "expired",
        }
    }

    /// Returns `true` for terminal states (`Resolved`, `Dismissed`, `Expired`).
    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Resolved { .. } | Self::Dismissed { .. } | Self::Expired { .. }
        )
    }

    /// Returns `true` for open non-terminal states (`Active`, `Acknowledged`, `Snoozed`).
    #[must_use]
    pub const fn is_open(&self) -> bool {
        !self.is_terminal()
    }
}

/// Bounded normalized priority score guaranteed within `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SalienceScore(f32);

impl SalienceScore {
    /// Clamps any finite `f32` into `[0.0, 1.0]` (non-finite inputs clamp to `0.0`).
    #[must_use]
    pub fn new(raw: f32) -> Self {
        if raw.is_finite() {
            Self(raw.clamp(0.0, 1.0))
        } else {
            Self(0.0)
        }
    }

    /// Underlying bounded `f32` value in `[0.0, 1.0]`.
    #[must_use]
    pub const fn value(self) -> f32 {
        self.0
    }
}

/// Typed navigation target allowing `Inspect / Jump` in GPUI to focus the originating surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", content = "value", rename_all = "snake_case")]
pub enum SourceRef {
    /// Jump to a conversation message (e.g. verification discrepancy).
    ConversationMessage {
        /// Owning conversation ID.
        conversation_id: ConversationId,
        /// Target message ID.
        message_id: MessageId,
    },
    /// Open Calendar view focused on event.
    CalendarEvent(EventId),
    /// Open Tasks view focused on task.
    Task(TaskId),
    /// Open Routines view focused on routine.
    Routine(RoutineId),
    /// Open Personal Library panel.
    LibraryPanel,
    /// Open Persona & Emotion Inspector panel.
    EmotionInspector(PersonaId),
    /// Open Diagnostics / Engine health view.
    EngineSettings,
    /// No specific target view.
    None,
}

/// Complete persisted Attention Beacon record (§4.14A).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Beacon {
    /// Time-ordered UUIDv7 beacon ID.
    pub id: BeaconId,
    /// Global or persona isolation scope.
    pub scope: BeaconScope,
    /// Structured kind payload.
    pub kind: BeaconKind,
    /// Urgency severity tier.
    pub severity: BeaconSeverity,
    /// Current lifecycle state.
    pub state: BeaconState,
    /// Deterministic bounded salience score `[0.0, 1.0]`.
    pub salience: SalienceScore,
    /// Deterministic deduplication key (unique across open states).
    pub dedup_key: String,
    /// Concise title (`<= 80` chars).
    pub title: String,
    /// Bounded summary (`<= 240` chars).
    pub summary: String,
    /// Typed navigation target for UI `Inspect / Jump`.
    pub source_ref: SourceRef,
    /// Creation UTC timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update UTC timestamp.
    pub updated_at: DateTime<Utc>,
    /// Optional automatic TTL expiration timestamp.
    pub expires_at: Option<DateTime<Utc>>,
    /// Number of severity escalations applied over the beacon's lifetime.
    pub escalation_count: u32,
    /// Whether this beacon may enter `[ACTIVE ATTENTION BEACONS]` prompt context.
    pub inject_into_context: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn salience_clamps_and_scope_isolates_accurately() {
        assert_eq!(SalienceScore::new(1.75).value(), 1.0);
        assert_eq!(SalienceScore::new(-0.3).value(), 0.0);
        assert_eq!(SalienceScore::new(f32::NAN).value(), 0.0);

        let p1 = PersonaId::new();
        let p2 = PersonaId::new();
        let scoped = BeaconScope::Persona(p1);
        assert!(scoped.visible_to(p1));
        assert!(!scoped.visible_to(p2));
        assert_eq!(
            BeaconScope::from_scope_key(&scoped.scope_key()),
            Some(scoped)
        );
        assert_eq!(
            BeaconScope::from_scope_key("global"),
            Some(BeaconScope::Global)
        );
        assert_eq!(BeaconScope::from_scope_key("persona:not-a-uuid"), None);
        assert_eq!(BeaconScope::from_scope_key("invalid"), None);
        assert!(
            BeaconState::Resolved {
                resolved_at: Utc::now(),
                resolution_note: None
            }
            .is_terminal()
        );
        assert!(BeaconState::Active.is_open());
    }
}
