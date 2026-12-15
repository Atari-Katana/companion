//! Rig tools for Calendar events and Routines over `CalendarService`.
//!
//! 1. Responsibility: Provides listing and creation tools for calendar events and recurring routines.
//! 2. Why it exists: Keeps calendar/routine tools focused and well within the 500-line ceiling.
//! 3. Architectural boundaries: Service tool adapters over `CalendarService`.
//! 4. Dependencies: `rig-core`, `schemars`, `serde`, `chrono`, `companion-calendar`.
//! 5. Relationships: Registered alongside `tools::tasks` by `crates/agents/src/runner.rs`.

use chrono::{DateTime, Duration, Utc};
use companion_calendar::{CalendarError, CalendarService, CreateEventParams};
use rig_core::tool::{Tool, ToolContext, ToolExecutionError, args_schema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(crate) fn map_calendar_error(err: CalendarError) -> ToolExecutionError {
    match err {
        CalendarError::InvalidTimezone(_)
        | CalendarError::InvalidRrule { .. }
        | CalendarError::InvalidRange(_)
        | CalendarError::DependencyCycle { .. } => {
            ToolExecutionError::invalid_args(err.to_string())
        }
        CalendarError::NotFound(_) => ToolExecutionError::not_found(err.to_string()),
        CalendarError::Storage(_) => ToolExecutionError::other(err.to_string()),
    }
}

pub(crate) fn parse_utc_rfc3339(
    raw: &str,
    field: &str,
) -> Result<DateTime<Utc>, ToolExecutionError> {
    DateTime::parse_from_rfc3339(raw.trim())
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| {
            ToolExecutionError::invalid_args(format!(
                "invalid RFC 3339 `{field}` timestamp `{raw}`: {e}"
            ))
        })
}

/// Arguments for `calendar_list_upcoming`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CalendarListArgs {
    /// Horizon in hours from now (clamped 1..=720; default 168 / 7 days).
    #[serde(default = "default_horizon_hours")]
    pub horizon_hours: i64,
}

const fn default_horizon_hours() -> i64 {
    168
}

/// Summary of a scheduled event occurrence.
#[derive(Debug, Serialize)]
pub struct CalendarEventItem {
    /// Event UUID.
    pub id: String,
    /// Title.
    pub title: String,
    /// UTC start timestamp.
    pub starts_at: String,
    /// UTC end timestamp.
    pub ends_at: String,
    /// IANA timezone.
    pub timezone: String,
    /// Event status (`scheduled`, `completed`, `cancelled`).
    pub status: String,
}

/// Rig tool listing upcoming calendar events with RRULE expansion.
#[derive(Clone)]
pub struct CalendarListUpcomingTool {
    calendar: CalendarService,
}

impl CalendarListUpcomingTool {
    /// Creates a new upcoming-events listing tool.
    #[must_use]
    pub const fn new(calendar: CalendarService) -> Self {
        Self { calendar }
    }
}

impl Tool for CalendarListUpcomingTool {
    const NAME: &'static str = "calendar_list_upcoming";
    type Args = CalendarListArgs;
    type Output = Vec<CalendarEventItem>;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "List scheduled calendar events (including RRULE recurrences) within the next `horizon_hours`."
            .to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let now = Utc::now();
        let hours = args.horizon_hours.clamp(1, 720);
        let events = self
            .calendar
            .list_events_in_window(now - Duration::hours(1), now + Duration::hours(hours))
            .await
            .map_err(map_calendar_error)?;

        Ok(events
            .into_iter()
            .map(|ev| CalendarEventItem {
                id: ev.id.to_string(),
                title: ev.title,
                starts_at: ev.starts_at.to_rfc3339(),
                ends_at: ev.ends_at.to_rfc3339(),
                timezone: ev.timezone,
                status: ev.status.as_str().to_owned(),
            })
            .collect())
    }
}

/// Arguments for `calendar_create_event`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CalendarCreateEventArgs {
    /// Short event title.
    pub title: String,
    /// Optional event notes/description.
    #[serde(default)]
    pub description: String,
    /// RFC 3339 start timestamp (e.g. `2026-12-14T15:00:00Z`).
    pub starts_at: String,
    /// RFC 3339 end timestamp.
    pub ends_at: String,
    /// IANA timezone name (defaults to `UTC`).
    #[serde(default = "default_utc")]
    pub timezone: String,
    /// Optional RFC 5545 RRULE expression (e.g. `FREQ=WEEKLY;BYDAY=MO`).
    #[serde(default)]
    pub rrule: Option<String>,
}

fn default_utc() -> String {
    "UTC".to_owned()
}

/// Rig tool creating a validated calendar event.
#[derive(Clone)]
pub struct CalendarCreateEventTool {
    calendar: CalendarService,
}

impl CalendarCreateEventTool {
    /// Creates a new calendar event creation tool.
    #[must_use]
    pub const fn new(calendar: CalendarService) -> Self {
        Self { calendar }
    }
}

impl Tool for CalendarCreateEventTool {
    const NAME: &'static str = "calendar_create_event";
    type Args = CalendarCreateEventArgs;
    type Output = CalendarEventItem;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Create a new calendar event with IANA timezone and optional RFC 5545 recurrence rule."
            .to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let title = args.title.trim();
        if title.is_empty() {
            return Err(ToolExecutionError::invalid_args("title must not be empty"));
        }
        let timezone = args.timezone.trim();
        if timezone.is_empty() {
            return Err(ToolExecutionError::invalid_args(
                "timezone must not be empty",
            ));
        }
        let rrule = args
            .rrule
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let starts_at = parse_utc_rfc3339(&args.starts_at, "starts_at")?;
        let ends_at = parse_utc_rfc3339(&args.ends_at, "ends_at")?;
        let ev = self
            .calendar
            .create_event(CreateEventParams {
                title: title.to_owned(),
                description: args.description.trim().to_owned(),
                starts_at,
                ends_at,
                timezone: timezone.to_owned(),
                rrule,
                linked_task_id: None,
            })
            .await
            .map_err(map_calendar_error)?;

        Ok(CalendarEventItem {
            id: ev.id.to_string(),
            title: ev.title,
            starts_at: ev.starts_at.to_rfc3339(),
            ends_at: ev.ends_at.to_rfc3339(),
            timezone: ev.timezone,
            status: ev.status.as_str().to_owned(),
        })
    }
}

/// Arguments for `routine_list`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct RoutineListArgs {}

/// Summary of one configured recurring routine.
#[derive(Debug, Serialize)]
pub struct RoutineSummaryItem {
    /// Routine UUID.
    pub id: String,
    /// Title.
    pub title: String,
    /// RFC 5545 recurrence expression.
    pub rrule: String,
    /// Target materialization kind.
    pub target_kind: String,
    /// Whether active.
    pub active: bool,
}

/// Rig tool listing configured routines.
#[derive(Clone)]
pub struct RoutineListTool {
    calendar: CalendarService,
}

impl RoutineListTool {
    /// Creates a new routine listing tool.
    #[must_use]
    pub const fn new(calendar: CalendarService) -> Self {
        Self { calendar }
    }
}

impl Tool for RoutineListTool {
    const NAME: &'static str = "routine_list";
    type Args = RoutineListArgs;
    type Output = Vec<RoutineSummaryItem>;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "List configured recurring routines and their RFC 5545 schedules.".to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        _args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let routines = self
            .calendar
            .list_routines()
            .await
            .map_err(map_calendar_error)?;
        Ok(routines
            .into_iter()
            .map(|r| RoutineSummaryItem {
                id: r.id.to_string(),
                title: r.title,
                rrule: r.rrule,
                target_kind: r.target_kind.as_str().to_owned(),
                active: r.active,
            })
            .collect())
    }
}
