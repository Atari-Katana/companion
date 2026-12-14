//! Typed error definitions for the Calendar, Routines & Task Management subsystem.
//!
//! 1. Responsibility: Defines `CalendarError` for timezone, RRULE, DAG cycle, and SQLite errors.
//! 2. Why it exists: Keeps scheduling and sync errors strongly typed for UI and Rig agents.
//! 3. Architectural boundaries: Service crate error type.
//! 4. Dependencies: `thiserror`, `dreadnought-storage`.
//! 5. Relationships: Returned by `CalendarService`, `recurrence`, and `sync`.

use thiserror::Error;

/// Errors emitted by calendar recurrence, routine materialization, DAG validation, or sync.
#[derive(Debug, Error)]
pub enum CalendarError {
    /// SQLite repository failure.
    #[error("calendar storage error: {0}")]
    Storage(#[from] dreadnought_storage::StorageError),

    /// Unrecognized IANA timezone string.
    #[error("invalid IANA timezone '{0}'")]
    InvalidTimezone(String),

    /// Invalid RFC 5545 RRULE syntax or validation failure.
    #[error("invalid RFC 5545 RRULE '{rule}': {details}")]
    InvalidRrule {
        /// Rule string that failed parsing or validation.
        rule: String,
        /// Exact parser/validator message.
        details: String,
    },

    /// Event end timestamp preceded start timestamp, or invalid time range.
    #[error("invalid time range: {0}")]
    InvalidRange(String),

    /// Adding a task dependency would create a cyclic dependency graph.
    #[error("task dependency cycle rejected between {task_id} and {depends_on}")]
    DependencyCycle {
        /// Dependent task ID.
        task_id: String,
        /// Proposed prerequisite task ID.
        depends_on: String,
    },

    /// Referenced event, task, or routine does not exist.
    #[error("calendar record not found: {0}")]
    NotFound(String),
}
