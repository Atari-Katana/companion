//! Rig tools for Task listing, creation, and bidirectional completion sync over `CalendarService`.
//!
//! 1. Responsibility: Provides `task_list`, `task_create`, and `task_set_status` Rig tool adapters.
//! 2. Why it exists: Keeps task CRUD tools cleanly separated from `calendar.rs` below 500 lines.
//! 3. Architectural boundaries: Service tool adapters over `CalendarService`.
//! 4. Dependencies: `rig-core`, `schemars`, `serde`, `dreadnought-{core,calendar}`.
//! 5. Relationships: Registered by `crates/agents/src/runner.rs`.

use dreadnought_calendar::{CalendarService, CreateTaskParams};
use dreadnought_core::{SyncOrigin, TaskId, TaskPriority, TaskStatus};
use rig_core::tool::{Tool, ToolContext, ToolExecutionError, args_schema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::calendar::parse_utc_rfc3339;

/// Arguments for `task_list`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct TaskListArgs {
    /// Optional status filter: `todo`, `in_progress`, `blocked`, `done`, `cancelled`.
    #[serde(default)]
    pub status: Option<String>,
}

/// Serialized task record returned to the agent.
#[derive(Debug, Serialize)]
pub struct TaskSummaryItem {
    /// Task UUID.
    pub id: String,
    /// Task title.
    pub title: String,
    /// Priority (`low`, `medium`, `high`, `critical`).
    pub priority: String,
    /// Status (`todo`, `in_progress`, `blocked`, `done`, `cancelled`).
    pub status: String,
    /// Optional RFC 3339 due timestamp.
    pub due_at: Option<String>,
}

/// Rig tool listing tracked tasks.
#[derive(Clone)]
pub struct TaskListTool {
    calendar: CalendarService,
}

impl TaskListTool {
    /// Creates a new task listing tool.
    #[must_use]
    pub const fn new(calendar: CalendarService) -> Self {
        Self { calendar }
    }
}

impl Tool for TaskListTool {
    const NAME: &'static str = "task_list";
    type Args = TaskListArgs;
    type Output = Vec<TaskSummaryItem>;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "List user tasks optionally filtered by status (`todo`, `in_progress`, `blocked`, `done`, `cancelled`)."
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
        let tasks = self
            .calendar
            .list_tasks()
            .await
            .map_err(ToolExecutionError::from_error)?;
        let filter = args.status.as_deref().map(str::to_ascii_lowercase);

        Ok(tasks
            .into_iter()
            .filter(|t| filter.as_deref().is_none_or(|f| t.status.as_str() == f))
            .map(|t| TaskSummaryItem {
                id: t.id.to_string(),
                title: t.title,
                priority: t.priority.as_str().to_owned(),
                status: t.status.as_str().to_owned(),
                due_at: t.due_at.map(|d| d.to_rfc3339()),
            })
            .collect())
    }
}

/// Arguments for `task_create`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct TaskCreateArgs {
    /// Task title.
    pub title: String,
    /// Optional task details.
    #[serde(default)]
    pub description: String,
    /// Priority: `low`, `medium`, `high`, or `critical` (default `medium`).
    #[serde(default)]
    pub priority: Option<String>,
    /// Optional RFC 3339 due timestamp.
    #[serde(default)]
    pub due_at: Option<String>,
}

/// Rig tool creating a persistent SQLite task.
#[derive(Clone)]
pub struct TaskCreateTool {
    calendar: CalendarService,
}

impl TaskCreateTool {
    /// Creates a new task creation tool.
    #[must_use]
    pub const fn new(calendar: CalendarService) -> Self {
        Self { calendar }
    }
}

impl Tool for TaskCreateTool {
    const NAME: &'static str = "task_create";
    type Args = TaskCreateArgs;
    type Output = TaskSummaryItem;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Create a new persistent user task with optional priority and due timestamp.".to_owned()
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
        let priority = match args.priority.as_deref() {
            None | Some("medium") => TaskPriority::Medium,
            Some("low") => TaskPriority::Low,
            Some("high") => TaskPriority::High,
            Some("critical") => TaskPriority::Critical,
            Some(other) => {
                return Err(ToolExecutionError::invalid_args(format!(
                    "unsupported priority `{other}`"
                )));
            }
        };
        let due_at = match args.due_at.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(parse_utc_rfc3339(raw, "due_at")?),
            _ => None,
        };
        let task = self
            .calendar
            .create_task(CreateTaskParams {
                title: title.to_owned(),
                description: args.description,
                priority,
                due_at,
                parent_task_id: None,
                dependencies: Vec::new(),
                linked_event_id: None,
            })
            .await
            .map_err(ToolExecutionError::from_error)?;

        Ok(TaskSummaryItem {
            id: task.id.to_string(),
            title: task.title,
            priority: task.priority.as_str().to_owned(),
            status: task.status.as_str().to_owned(),
            due_at: task.due_at.map(|d| d.to_rfc3339()),
        })
    }
}

/// Arguments for `task_set_status`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct TaskSetStatusArgs {
    /// UUID of the task to update.
    pub task_id: String,
    /// New status: `todo`, `in_progress`, `blocked`, `done`, or `cancelled`.
    pub status: String,
}

/// Output confirming task status update and bidirectional sync propagation.
#[derive(Debug, Serialize)]
pub struct TaskSetStatusOutput {
    /// Updated task UUID.
    pub task_id: String,
    /// Persisted status.
    pub status: String,
}

/// Rig tool updating task status with bidirectional Calendar Event sync.
#[derive(Clone)]
pub struct TaskSetStatusTool {
    calendar: CalendarService,
}

impl TaskSetStatusTool {
    /// Creates a new task status updater tool.
    #[must_use]
    pub const fn new(calendar: CalendarService) -> Self {
        Self { calendar }
    }
}

impl Tool for TaskSetStatusTool {
    const NAME: &'static str = "task_set_status";
    type Args = TaskSetStatusArgs;
    type Output = TaskSetStatusOutput;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Update a task's status (`todo`, `in_progress`, `blocked`, `done`, `cancelled`), syncing linked calendar events."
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
        let task_id: TaskId = args
            .task_id
            .trim()
            .parse()
            .map_err(|_| ToolExecutionError::invalid_args("invalid task_id UUID"))?;
        let status = match args.status.trim() {
            "todo" => TaskStatus::Todo,
            "in_progress" => TaskStatus::InProgress,
            "blocked" => TaskStatus::Blocked,
            "done" => TaskStatus::Done,
            "cancelled" => TaskStatus::Cancelled,
            other => {
                return Err(ToolExecutionError::invalid_args(format!(
                    "unsupported status `{other}`"
                )));
            }
        };
        self.calendar
            .set_task_status(task_id, status, SyncOrigin::Direct)
            .await
            .map_err(ToolExecutionError::from_error)?;

        Ok(TaskSetStatusOutput {
            task_id: task_id.to_string(),
            status: status.as_str().to_owned(),
        })
    }
}
