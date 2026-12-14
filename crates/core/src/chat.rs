//! Shared conversational and engine health domain records.
//!
//! 1. Responsibility: Defines conversation, message, role, completion status, and health value objects.
//! 2. Why it exists: Decouples persistence and streaming engine representations from GPUI views.
//! 3. Architectural boundaries: Pure serializable domain structs; no database or UI logic.
//! 4. Dependencies: `chrono`, `serde`, `crate::ids`.
//! 5. Relationships: Persisted by `crates/storage`, updated by `crates/engine`, rendered by `crates/ui`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{ConversationId, MessageId, PersonaId};

/// Conversational author role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    /// System prompt or operational instructions.
    System,
    /// Human user prompt.
    User,
    /// Assistant response (final answer plus optional reasoning).
    Assistant,
    /// Tool execution output.
    Tool,
}

impl MessageRole {
    /// Returns the canonical lowercase string stored in SQLite and sent to Dreadnought.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }

    /// Parses a stored role string.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "system" => Some(Self::System),
            "user" => Some(Self::User),
            "assistant" => Some(Self::Assistant),
            "tool" => Some(Self::Tool),
            _ => None,
        }
    }
}

/// Lifecycle state of a persisted message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    /// Actively receiving streaming deltas.
    Streaming,
    /// Finished normally.
    Completed,
    /// Aborted mid-stream by user cancellation (partial text preserved).
    Cancelled,
    /// Terminated with an engine or transport error.
    Error,
}

impl MessageStatus {
    /// Returns the canonical string stored in SQLite.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Streaming => "streaming",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Error => "error",
        }
    }

    /// Parses a stored status string.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "streaming" => Some(Self::Streaming),
            "completed" => Some(Self::Completed),
            "cancelled" => Some(Self::Cancelled),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// Persisted conversation metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationRecord {
    /// Unique conversation ID.
    pub id: ConversationId,
    /// Owning persona ID.
    pub persona_id: PersonaId,
    /// Display title.
    pub title: String,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last update timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

/// Persisted chat message with separated reasoning and final response content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageRecord {
    /// Time-ordered message ID.
    pub id: MessageId,
    /// Parent conversation ID.
    pub conversation_id: ConversationId,
    /// Owning persona ID.
    pub persona_id: PersonaId,
    /// Author role.
    pub role: MessageRole,
    /// Final visible message text (never contains raw `<think>` tags).
    pub content: String,
    /// Optional internal reasoning / thinking trace kept strictly separate from `content`.
    pub reasoning_content: Option<String>,
    /// Completion or cancellation state.
    pub status: MessageStatus,
    /// Completion token count reported by Dreadnought, if available.
    pub token_count: Option<u32>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// High-level connectivity status of the Dreadnought inference server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineHealthState {
    /// Health status not yet probed.
    Unknown,
    /// `/health` returned HTTP 200 `{"status":"ok"}`.
    Healthy,
    /// `/health` returned HTTP 503 or non-ok status.
    Unavailable,
    /// TCP/HTTP connection failed.
    Unreachable,
}
