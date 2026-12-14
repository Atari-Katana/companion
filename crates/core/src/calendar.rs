//! Calendar events, RFC 5545 routines, tasks with DAG dependencies, reminders, and sync types.
//!
//! 1. Responsibility: Defines strongly typed schedule records shared across `storage`, `calendar`, `context`, `agents`, `beacons`, and `ui`.
//! 2. Why it exists: Keeps scheduling entities pure domain values free of SQLx/GPUI dependencies.
//! 3. Architectural boundaries: Domain Core value objects.
//! 4. Dependencies: `chrono`, `serde`, `crate::ids::{EventId,RoutineId,TaskId}`.
//! 5. Relationships: Persisted by `CalendarRepository` and orchestrated by `crates/calendar`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{EventId, RoutineId, TaskId};

/// Lifecycle state of a scheduled calendar event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventStatus {
    /// Upcoming or in-progress scheduled event.
    Scheduled,
    /// Completed (directly or via linked task completion sync).
    Completed,
    /// Cancelled event.
    Cancelled,
}

impl EventStatus {
    /// SQLite string encoding.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parses SQLite string encoding.
    #[must_use]
    pub fn from_db_str(s: &str) -> Self {
        match s {
            "completed" => Self::Completed,
            "cancelled" => Self::Cancelled,
            _ => Self::Scheduled,
        }
    }
}

/// Priority level assigned to a task or routine-materialized task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    /// Low urgency.
    Low,
    /// Standard priority.
    Medium,
    /// Elevated priority.
    High,
    /// Critical deadline or blocker.
    Critical,
}

impl TaskPriority {
    /// SQLite string encoding.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }

    /// Parses SQLite string encoding.
    #[must_use]
    pub fn from_db_str(s: &str) -> Self {
        match s {
            "low" => Self::Low,
            "high" => Self::High,
            "critical" => Self::Critical,
            _ => Self::Medium,
        }
    }
}

/// Lifecycle state of a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    /// Not started.
    Todo,
    /// Currently being worked on.
    InProgress,
    /// Blocked on unfinished dependency.
    Blocked,
    /// Completed.
    Done,
    /// Cancelled.
    Cancelled,
}

impl TaskStatus {
    /// SQLite string encoding.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parses SQLite string encoding.
    #[must_use]
    pub fn from_db_str(s: &str) -> Self {
        match s {
            "in_progress" => Self::InProgress,
            "blocked" => Self::Blocked,
            "done" => Self::Done,
            "cancelled" => Self::Cancelled,
            _ => Self::Todo,
        }
    }
}

/// What a routine materializes when an occurrence fires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineTargetKind {
    /// Materializes a `CalendarEvent` only.
    EventOnly,
    /// Materializes a `TaskRecord` only.
    TaskOnly,
    /// Materializes both a linked `CalendarEvent` and `TaskRecord`.
    Both,
}

impl RoutineTargetKind {
    /// SQLite string encoding.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EventOnly => "event_only",
            Self::TaskOnly => "task_only",
            Self::Both => "both",
        }
    }

    /// Parses SQLite string encoding.
    #[must_use]
    pub fn from_db_str(s: &str) -> Self {
        match s {
            "event_only" => Self::EventOnly,
            "task_only" => Self::TaskOnly,
            _ => Self::Both,
        }
    }
}

/// Loop-prevention guard distinguishing direct user/agent edits from propagated bidirectional syncs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncOrigin {
    /// Initiated directly on this entity; propagates atomically to linked entity.
    Direct,
    /// Propagated from the linked counterpart; must NOT re-propagate.
    Propagated,
}

/// SQLite-backed calendar event (supports IANA timezone and optional RFC 5545 RRULE).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarEvent {
    /// Unique event identifier.
    pub id: EventId,
    /// Short title.
    pub title: String,
    /// Detailed event description.
    pub description: String,
    /// Event start timestamp (UTC).
    pub starts_at: DateTime<Utc>,
    /// Event end timestamp (UTC).
    pub ends_at: DateTime<Utc>,
    /// IANA timezone name (e.g. `"America/New_York"`, `"UTC"`).
    pub timezone: String,
    /// Optional RFC 5545 RRULE string (e.g. `"FREQ=WEEKLY;BYDAY=MO,WE,FR"`).
    pub rrule: Option<String>,
    /// Event completion/cancellation state.
    pub status: EventStatus,
    /// Optional linked task kept in transactional sync.
    pub linked_task_id: Option<TaskId>,
    /// Optional originating routine ID if materialized automatically.
    pub routine_id: Option<RoutineId>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp.
    pub updated_at: DateTime<Utc>,
}

/// SQLite-backed user task supporting subtasks, DAG dependencies, and linked event sync.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRecord {
    /// Unique task identifier.
    pub id: TaskId,
    /// Task title.
    pub title: String,
    /// Task details.
    pub description: String,
    /// Task priority.
    pub priority: TaskPriority,
    /// Optional due timestamp (UTC).
    pub due_at: Option<DateTime<Utc>>,
    /// Task status.
    pub status: TaskStatus,
    /// Optional parent task ID for subtask hierarchy.
    pub parent_task_id: Option<TaskId>,
    /// Task IDs that must complete before this task.
    pub dependencies: Vec<TaskId>,
    /// Optional linked calendar event kept in transactional sync.
    pub linked_event_id: Option<EventId>,
    /// Optional originating routine ID if materialized automatically.
    pub routine_id: Option<RoutineId>,
    /// Completion timestamp, if `status == TaskStatus::Done`.
    pub completed_at: Option<DateTime<Utc>>,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Recurring routine definition capable of idempotent event/task materialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineRecord {
    /// Unique routine identifier.
    pub id: RoutineId,
    /// Routine title.
    pub title: String,
    /// Routine notes.
    pub description: String,
    /// IANA timezone name for DST-aware recurrence evaluation.
    pub timezone: String,
    /// Local anchor start timestamp for the RRULE.
    pub starts_at: DateTime<Utc>,
    /// RFC 5545 RRULE string.
    pub rrule: String,
    /// Whether occurrences materialize events, tasks, or both.
    pub target_kind: RoutineTargetKind,
    /// Priority assigned to materialized tasks.
    pub default_priority: TaskPriority,
    /// Event duration in minutes when generating events.
    pub duration_minutes: i64,
    /// Whether this routine actively materializes on heartbeat ticks.
    pub active: bool,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
}

/// Scheduled reminder linked to an event or task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderRecord {
    /// Unique reminder identifier.
    pub id: String,
    /// Optional associated event ID.
    pub event_id: Option<EventId>,
    /// Optional associated task ID.
    pub task_id: Option<TaskId>,
    /// Reminder fire timestamp (UTC).
    pub remind_at: DateTime<Utc>,
    /// Reminder summary label.
    pub title: String,
    /// Non-null once the reminder has been dispatched/caught up.
    pub fired_at: Option<DateTime<Utc>>,
}
