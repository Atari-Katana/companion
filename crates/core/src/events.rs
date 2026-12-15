//! Typed in-process broadcast event bus for subsystem coordination.
//!
//! 1. Responsibility: Provides `EventBus` and `DomainEvent` for non-blocking cross-crate signaling.
//! 2. Why it exists: Decouples producers (`engine`, `progress`, `storage`) from consumers (`ui`, `beacons`).
//! 3. Architectural boundaries: Domain Core; uses `tokio::sync::broadcast` without owning tasks.
//! 4. Dependencies: `tokio`, `chrono`, `serde`, `crate::chat`, `crate::ids`.
//! 5. Relationships: Instantiated once in `crates/app` and passed to service layers.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::chat::EngineHealthState;
use crate::ids::{
    BeaconId, ConversationId, EventId, MessageId, OperationId, PersonaId, RoutineId, TaskId,
};

/// Domain events broadcast across background services.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DomainEvent {
    /// Emitted when Dreadnought `/health` probe state or latency changes.
    EngineHealthChanged {
        /// Current health state.
        state: EngineHealthState,
        /// Probe round-trip latency in milliseconds, if reachable.
        latency_ms: Option<u64>,
        /// Optional diagnostic summary on degraded/unreachable states.
        error_summary: Option<String>,
        /// Observation timestamp.
        observed_at: DateTime<Utc>,
    },

    /// Emitted when a conversation's messages or metadata are updated.
    ConversationUpdated {
        /// Affected conversation.
        conversation_id: ConversationId,
    },

    /// Emitted when a tracked long-running operation fails.
    ProgressFailed {
        /// Operation ID.
        operation_id: OperationId,
        /// Human-readable operation description.
        label: String,
        /// Exact error message.
        error: String,
    },

    /// Emitted after an atomic persona switch completes.
    PersonaSwitched {
        /// Previous active persona.
        from: PersonaId,
        /// Newly active persona.
        to: PersonaId,
    },

    /// Emitted when a persona's affective state shifts noticeably.
    EmotionUpdated {
        /// Owning persona.
        persona_id: PersonaId,
        /// Dominant English emotion label.
        dominant_emotion: String,
        /// Euclidean PAD delta magnitude.
        delta_magnitude: f32,
    },

    /// Emitted after `jamjet-engram` memory consolidation completes for a persona.
    MemoryConsolidated {
        /// Consolidated persona scope.
        persona_id: PersonaId,
        /// Number of merged/deduped or summarized facts.
        merged_count: usize,
        /// Summary status string.
        status: String,
    },

    /// Emitted when `~/library` scanning detects newly stabilized or changed files.
    LibraryFilesDetected {
        /// Number of promptable files awaiting decision.
        count: usize,
        /// Relative path preview list.
        paths_preview: Vec<String>,
    },

    /// Emitted when a Chain of Verification pass completes for an assistant message.
    VerificationCompleted {
        /// Assistant message identifier.
        message_id: MessageId,
        /// Number of flagged discrepancies or unsupported claims.
        discrepancy_count: usize,
    },

    /// Emitted when a calendar reminder fires (on time or during downtime catch-up).
    CalendarReminderDue {
        /// Optional event associated with the reminder.
        event_id: Option<EventId>,
        /// Optional task associated with the reminder.
        task_id: Option<TaskId>,
        /// Reminder title.
        title: String,
        /// Scheduled reminder timestamp.
        remind_at: DateTime<Utc>,
    },

    /// Emitted when an overdue unfinished task is detected.
    TaskOverdueDetected {
        /// Overdue task identifier.
        task_id: TaskId,
        /// Task title.
        title: String,
        /// Original due timestamp.
        due_at: DateTime<Utc>,
    },

    /// Emitted when a routine materializes an occurrence.
    RoutineDue {
        /// Originating routine identifier.
        routine_id: RoutineId,
        /// Routine title.
        title: String,
        /// Occurrence timestamp.
        scheduled_for: DateTime<Utc>,
    },

    /// Emitted when a Rig agent run flags a situation requiring explicit operator attention.
    AgentActionRequired {
        /// Agent profile name.
        agent_name: String,
        /// Agent run identifier.
        run_id: String,
        /// Concise attention reason.
        reason: String,
    },

    /// Emitted whenever an Attention Beacon is created, escalated, or transitioned.
    BeaconUpdated {
        /// Affected beacon ID.
        beacon_id: BeaconId,
    },

    /// Emitted every 5 heartbeats when a closed-loop autotuner cycle finishes.
    AutotuneCycleCompleted {
        /// Monotonic autotuner cycle sequence number.
        cycle: u64,
        /// Heartbeat tick sequence that triggered the cycle.
        tick_seq: u64,
        /// Composite objective score in `[0.0, 1.0]`.
        composite_score: f64,
        /// Throughput objective sub-score in `[0.0, 1.0]`.
        throughput_score: f64,
        /// Accuracy objective sub-score in `[0.0, 1.0]`.
        accuracy_score: f64,
        /// Canonical key inspected or adjusted in this cycle.
        tuned_key: String,
        /// Whether the prior candidate was kept/promoted (`true`) or rolled back (`false`).
        accepted: bool,
    },
}

/// Thread-safe broadcast hub wrapping `tokio::sync::broadcast::Sender`.
#[derive(Debug, Clone)]
pub struct EventBus {
    tx: broadcast::Sender<DomainEvent>,
}

impl EventBus {
    /// Creates a new `EventBus` with the given ring-buffer capacity.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity.max(16));
        Self { tx }
    }

    /// Publishes an event; returns the number of active subscribers (0 is valid).
    pub fn publish(&self, event: DomainEvent) -> usize {
        self.tx.send(event).unwrap_or(0)
    }

    /// Subscribes to future domain events.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<DomainEvent> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(256)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_bus_delivers_published_events() {
        let bus = EventBus::new(16);
        let mut rx = bus.subscribe();
        let conv = ConversationId::new();
        let count = bus.publish(DomainEvent::ConversationUpdated {
            conversation_id: conv,
        });
        assert_eq!(count, 1);
        let received = rx.try_recv().expect("event received");
        assert_eq!(
            received,
            DomainEvent::ConversationUpdated {
                conversation_id: conv
            }
        );
    }
}
