#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Core domain primitives, typed identifiers, configuration schemas, and in-process event bus.
//!
//! 1. Responsibility: Provides foundational IDs, configuration loading, chat models, errors, and events.
//! 2. Why it exists: Eliminates circular dependencies and keeps domain schemas pure.
//! 3. Architectural boundaries: Domain Core layer; zero dependencies on GPUI, SQLite, or HTTP clients.
//! 4. Dependencies: `uuid`, `chrono`, `serde`, `toml`, `thiserror`, `tokio::sync::broadcast`, `dirs`.
//! 5. Relationships: Imported by every other crate in the `companion` workspace.

pub mod calendar;
pub mod chat;
pub mod config;
pub mod epistemic;
pub mod epistemic_history;
pub mod error;
pub mod events;
pub mod ids;
pub mod library;
pub mod perf;
pub mod persona;
pub mod persona_kernel;
pub mod signal_rules;
pub mod signals;
pub mod tools;
pub mod tuning;
pub mod verify;

pub use calendar::{
    CalendarEvent, EventStatus, ReminderRecord, RoutineRecord, RoutineTargetKind, SyncOrigin,
    TaskPriority, TaskRecord, TaskStatus,
};
pub use signal_rules::{QuietHoursConfig, SignalEvent, SignalRule};
pub use signals::{
    SalienceScore, Signal, SignalKind, SignalScope, SignalSeverity, SignalState, SourceRef,
};

pub use chat::{ConversationRecord, EngineHealthState, MessageRecord, MessageRole, MessageStatus};
pub use config::{
    AppConfig, EngineConfig, FontRole, FontRoleConfig, ProgressConfig, StorageConfig,
    TypographyConfig, VerifyConfig,
};
pub use epistemic::{
    AuthorityTier, EPISTEMIC_METADATA_KEY, EPISTEMIC_SCHEMA_VERSION, EpistemicStatus,
    MAX_SOURCE_QUOTE_CHARS, MemoryProvenanceRecord,
};
pub use epistemic_history::{
    ConfidenceSource, ConflictKind, ConflictStatus, ExtractionMethod, MemoryConflictRecord,
    MemoryEvidenceLink, MemoryEvidenceRelation, MemoryTransitionKind, MemoryTransitionRecord,
    TemporalValidityKind,
};
pub use error::CoreError;
pub use events::{DomainEvent, EventBus};
pub use ids::{
    ConversationId, EventId, LibraryFileId, MessageId, OperationId, PersonaId, RoutineId, SignalId,
    TaskId, ToolExecutionId, TurnId,
};
pub use library::{LibraryFileRecord, LibraryFileStatus};
pub use perf::{
    LifecycleReport, LifecycleStage, PerfRecorder, StageStats, StageTiming, TurnLifecycleTrace,
};
pub use persona::{PersonaRecord, VoiceMetadata};
pub use persona_kernel::{
    CLARA_CANONICAL_PERSONA_KERNEL, CLARA_PERSONA_KERNEL_VERSION, DEFAULT_PERSONA_NAME,
};
pub use tools::{ToolExecutionRecord, ToolExecutionStatus};
pub use tuning::{
    TunableBounds, TunableDescriptor, TunableValue, TuningConfig, TuningDomain, TuningObjective,
    TuningTelemetry, all_descriptors, current_tuning, descriptor_by_key, global_telemetry,
    install_tuning, reset_tuning,
};
pub use verify::{
    ClaimVerificationOutcome, ClaimVerificationResult, DiscrepancySeverity,
    VerificationDiscrepancy, VerificationQa, VerificationReport, VerificationStatus, VerifyStage,
};
