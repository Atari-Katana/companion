#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! RFC 5545 recurrence calendar, routines, tasks, reminders, and transactional bidirectional sync.
//!
//! 1. Responsibility: Manages calendar events, tasks, routines, reminders, and catch-up processing.
//! 2. Why it exists: Provides DST-safe recurrence scheduling and loop-free event/task sync.
//! 3. Architectural boundaries: Service crate; coordinates domain calendar rules and SQLite persistence.
//! 4. Dependencies: `rrule`, `chrono`, `chrono-tz`, `dreadnought-{core,storage}`, `thiserror`, `uuid`.
//! 5. Relationships: Consumed by `crates/app`, `crates/context`, `crates/agents`, `crates/beacons`, and `crates/ui`.

mod catchup;
pub mod error;
pub mod recurrence;
pub mod service;
pub mod sync;

pub use error::CalendarError;
pub use recurrence::{
    expand_rrule_occurrences, parse_timezone, resolve_local_datetime, validate_rrule,
};
pub use service::{
    CalendarService, CatchupSummary, CreateEventParams, CreateRoutineParams, CreateTaskParams,
};
