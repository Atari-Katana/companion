//! Visible agent tool-execution lifecycle records persisted to SQLite and rendered in GPUI.
//!
//! 1. Responsibility: Defines `ToolExecutionStatus` and `ToolExecutionRecord`.
//! 2. Why it exists: Gives `storage`, `agents`, `app`, and `ui` a typed contract for tool cards.
//! 3. Architectural boundaries: Pure domain value types; no UI or Rig crate imports.
//! 4. Dependencies: `chrono`, `serde`, `crate::ids::{MessageId,ToolExecutionId}`.
//! 5. Relationships: Written by `ToolRepository`, emitted in `UiEvent`, rendered in `tool_cards.rs`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{MessageId, ToolExecutionId};

/// Execution status of a single tool invocation within an agent turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolExecutionStatus {
    /// Currently executing.
    Running,
    /// Returned `Ok` output.
    Completed,
    /// Returned an explicit tool or execution error.
    Failed,
    /// Rejected by agent permission policy before execution.
    Denied,
}

impl ToolExecutionStatus {
    /// SQLite string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Denied => "denied",
        }
    }

    /// Parses SQLite status text.
    #[must_use]
    pub fn from_db_str(s: &str) -> Self {
        match s {
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "denied" => Self::Denied,
            _ => Self::Running,
        }
    }
}

/// Persisted record of a tool invocation linked to an assistant turn message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolExecutionRecord {
    /// Unique tool execution identifier.
    pub id: ToolExecutionId,
    /// Owning assistant message ID.
    pub message_id: MessageId,
    /// Registered tool name.
    pub tool_name: String,
    /// Sanitized/redacted JSON arguments string safe for UI display.
    pub sanitized_args_json: String,
    /// Bounded output summary when completed.
    pub result_summary: Option<String>,
    /// Exact non-swallowed error text when failed or denied.
    pub error_text: Option<String>,
    /// Wall-clock duration in milliseconds.
    pub duration_ms: Option<i64>,
    /// Current lifecycle state.
    pub status: ToolExecutionStatus,
    /// Start timestamp (UTC).
    pub created_at: DateTime<Utc>,
}
