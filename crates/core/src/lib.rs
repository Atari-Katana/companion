#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Core domain primitives, typed identifiers, configuration schemas, and in-process event bus.
//!
//! 1. Responsibility: Provides foundational IDs, configuration loading, chat models, errors, and events.
//! 2. Why it exists: Eliminates circular dependencies and keeps domain schemas pure.
//! 3. Architectural boundaries: Domain Core layer; zero dependencies on GPUI, SQLite, or HTTP clients.
//! 4. Dependencies: `uuid`, `chrono`, `serde`, `toml`, `thiserror`, `tokio::sync::broadcast`, `dirs`.
//! 5. Relationships: Imported by every other crate in the `companion` workspace.

pub mod beacon_rules;
pub mod beacons;
pub mod calendar;
pub mod chat;
pub mod config;
pub mod error;
pub mod events;
pub mod ids;
pub mod library;
pub mod persona;
pub mod tools;
pub mod tuning;
pub mod verify;

pub use beacon_rules::{BeaconEvent, BeaconRule, QuietHoursConfig};
pub use beacons::{
    Beacon, BeaconKind, BeaconScope, BeaconSeverity, BeaconState, SalienceScore, SourceRef,
};
pub use calendar::{
    CalendarEvent, EventStatus, ReminderRecord, RoutineRecord, RoutineTargetKind, SyncOrigin,
    TaskPriority, TaskRecord, TaskStatus,
};

pub use chat::{ConversationRecord, EngineHealthState, MessageRecord, MessageRole, MessageStatus};
pub use config::{
    AppConfig, EngineConfig, FontRole, FontRoleConfig, ProgressConfig, StorageConfig,
    TypographyConfig, VerifyConfig,
};
pub use error::CoreError;
pub use events::{DomainEvent, EventBus};
pub use ids::{
    BeaconId, ConversationId, EventId, LibraryFileId, MessageId, OperationId, PersonaId, RoutineId,
    TaskId, ToolExecutionId, TurnId,
};
pub use library::{LibraryFileRecord, LibraryFileStatus};
pub use persona::{PersonaRecord, VoiceMetadata};
pub use tools::{ToolExecutionRecord, ToolExecutionStatus};
pub use tuning::{
    TunableBounds, TunableDescriptor, TunableValue, TuningConfig, TuningDomain, TuningObjective,
    TuningTelemetry, all_descriptors, current_tuning, descriptor_by_key, global_telemetry,
    install_tuning, reset_tuning,
};
pub use verify::{
    DiscrepancySeverity, VerificationDiscrepancy, VerificationQa, VerificationReport, VerifyStage,
};
