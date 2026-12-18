//! Canonical conversation history normalization and wire-safe control-token neutralization.
//!
//! 1. Responsibility: Defines canonical history policies, non-destructive assistant cleanup, and ChatML escaping.
//! 2. Why it exists: Prevents destructive heuristic truncation while blocking prompt-boundary injection on wire payloads.
//! 3. Architectural boundaries: Pure deterministic context transforms; zero SQLite writes or network I/O.
//! 4. Dependencies: `companion-core`, `companion-engine`.
//! 5. Relationships: Used by `crates/context/src/assembler.rs` and `crates/app/src/turn_runner.rs`.

use std::borrow::Cow;

use companion_core::{MessageRecord, MessageRole, MessageStatus};
use companion_engine::ChatPromptMessage;
use engram::TokenEstimator;

const CHATML_MARKERS: [&str; 3] = ["<|im_start|>", "<|im_end|>", "<|endoftext|>"];

/// Canonical conversational author role separated from message text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanonicalRole {
    /// System prompt or operational instructions.
    System,
    /// Human user turn.
    User,
    /// Assistant response turn.
    Assistant,
    /// Tool output turn.
    Tool,
}

impl From<MessageRole> for CanonicalRole {
    fn from(role: MessageRole) -> Self {
        match role {
            MessageRole::System => Self::System,
            MessageRole::User => Self::User,
            MessageRole::Assistant => Self::Assistant,
            MessageRole::Tool => Self::Tool,
        }
    }
}

impl CanonicalRole {
    /// Returns the OpenAI/Dreadnought wire role string.
    #[must_use]
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }
}

/// Typed representation of a history message before wire-boundary encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalMessage {
    /// Author role carried structurally rather than parsed from text.
    pub role: CanonicalRole,
    /// Visible message content preserved without destructive truncation.
    pub content: String,
}

/// Explicit policy governing which persisted records enter future model context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryPolicy {
    /// Exclude `Streaming`, `Cancelled`, and `Error` messages from prompt history.
    pub completed_only: bool,
    /// Exclude user inputs whose immediately following assistant turn was aborted (`Cancelled` / `Error`).
    pub exclude_aborted_turn_pairs: bool,
    /// Strip a well-formed leading `<think>...</think>` prefix when separated reasoning is absent.
    pub strip_leading_legacy_think: bool,
    /// Drop orphaned leading `assistant` messages when a subsequent `user` turn exists.
    pub drop_orphaned_leading_assistant: bool,
}

impl Default for HistoryPolicy {
    fn default() -> Self {
        Self {
            completed_only: true,
            exclude_aborted_turn_pairs: true,
            strip_leading_legacy_think: true,
            drop_orphaned_leading_assistant: true,
        }
    }
}

/// Filters raw chronological DB messages according to `policy` while preserving completed turns.
#[must_use]
pub fn filter_history_records(
    history: &[MessageRecord],
    policy: HistoryPolicy,
) -> Vec<&MessageRecord> {
    let mut kept = Vec::with_capacity(history.len());
    for (idx, msg) in history.iter().enumerate() {
        if policy.completed_only && msg.status != MessageStatus::Completed {
            continue;
        }
        if policy.exclude_aborted_turn_pairs
            && msg.role == MessageRole::User
            && let Some(next) = history.get(idx + 1)
            && next.role == MessageRole::Assistant
            && next.status != MessageStatus::Completed
        {
            continue;
        }
        kept.push(msg);
    }
    kept
}

/// Normalizes persisted assistant content without truncating legitimate `\nuser\n`, `\nassistant\n`,
/// code blocks, or literal `<think>` discussions.
///
/// Only removes a well-formed leading `<think>...</think>` block when `has_separated_reasoning`
/// is `false` (for legacy rows persisted before reasoning separation). Unclosed `<think>` tags
/// and later content are preserved intact.
#[must_use]
pub fn normalize_historical_assistant_content(
    raw: &str,
    has_separated_reasoning: bool,
) -> Cow<'_, str> {
    if has_separated_reasoning {
        return Cow::Borrowed(raw);
    }
    let trimmed_start = raw.trim_start();
    if let Some(after_open) = trimmed_start.strip_prefix("<think>")
        && let Some(close_idx) = after_open.find("</think>")
    {
        let visible = after_open[close_idx + "</think>".len()..].trim_start();
        return Cow::Owned(visible.to_owned());
    }
    Cow::Borrowed(raw)
}

/// Neutralizes raw ChatML control tokens at the outbound wire boundary without mutating SQLite.
///
/// Inserts a zero-width space after `<` inside `<|im_start|>`, `<|im_end|>`, and `<|endoftext|>`
/// so user or historical text cannot inject fake role boundaries into prompt templates.
#[must_use]
pub fn neutralize_control_tokens(text: &str) -> Cow<'_, str> {
    if !text.contains("<|") {
        return Cow::Borrowed(text);
    }
    let has_marker = CHATML_MARKERS.iter().any(|m| text.contains(m));
    if !has_marker {
        return Cow::Borrowed(text);
    }
    let replaced = text
        .replace("<|im_start|>", "<\u{200B}|im_start|>")
        .replace("<|im_end|>", "<\u{200B}|im_end|>")
        .replace("<|endoftext|>", "<\u{200B}|endoftext|>");
    Cow::Owned(replaced)
}

/// Converts a persisted [`MessageRecord`] into a wire-safe [`ChatPromptMessage`] if eligible under `policy`.
#[must_use]
pub fn to_wire_history_message(
    msg: &MessageRecord,
    policy: HistoryPolicy,
) -> Option<ChatPromptMessage> {
    if policy.completed_only && msg.status != MessageStatus::Completed {
        return None;
    }
    let has_separated_reasoning = msg
        .reasoning_content
        .as_deref()
        .is_some_and(|r| !r.trim().is_empty());

    let normalized: Cow<'_, str> =
        if msg.role == MessageRole::Assistant && policy.strip_leading_legacy_think {
            normalize_historical_assistant_content(&msg.content, has_separated_reasoning)
        } else {
            Cow::Borrowed(msg.content.as_str())
        };
    if normalized.trim().is_empty() {
        return None;
    }
    let wire_content = neutralize_control_tokens(normalized.as_ref()).into_owned();
    Some(ChatPromptMessage {
        role: CanonicalRole::from(msg.role).as_wire_str().to_owned(),
        content: wire_content,
    })
}

/// Drops orphaned leading `assistant` messages after oldest-turn truncation when a `user` turn follows.
pub fn drop_orphaned_leading_assistants(messages: &mut Vec<ChatPromptMessage>) {
    if !messages.iter().any(|m| m.role == "user") {
        return;
    }
    let first_non_asst = messages
        .iter()
        .position(|m| m.role != "assistant")
        .unwrap_or(messages.len());
    if first_non_asst > 0 {
        messages.drain(..first_non_asst);
    }
}

/// Extracts budgeted, neutralized prior conversational turns (excluding system preamble and latest user message)
/// for Agent and Verification sub-pipelines.
#[must_use]
pub fn build_prior_history_messages(assembled: &[ChatPromptMessage]) -> Vec<ChatPromptMessage> {
    let mut non_system: Vec<ChatPromptMessage> = assembled
        .iter()
        .filter(|m| m.role != "system")
        .cloned()
        .collect();
    if non_system.last().is_some_and(|m| m.role == "user") {
        non_system.pop();
    }
    non_system
}

/// Binary-searches the longest UTF-8-safe prefix of `text` fitting within `max_tokens` (adding `"..."` if truncated).
pub(crate) fn fit_to_token_budget(
    est: &dyn TokenEstimator,
    text: &str,
    max_tokens: usize,
) -> String {
    if max_tokens == 0 || text.is_empty() {
        return String::new();
    }
    if est.estimate(text) <= max_tokens {
        return text.to_owned();
    }
    let suffix = if max_tokens >= 2 { "..." } else { "" };
    let mut lo = 0_usize;
    let mut hi = text.len();
    let mut scratch = String::new();
    let mut best_prefix_len = 0_usize;
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let mut end_idx = mid;
        while end_idx > lo && !text.is_char_boundary(end_idx) {
            end_idx -= 1;
        }
        if end_idx == lo {
            let ch_len = text[lo..].chars().next().map_or(0, char::len_utf8);
            if lo + ch_len > hi || ch_len == 0 {
                break;
            }
            end_idx = lo + ch_len;
        }
        let prefix = text[..end_idx].trim_end();
        let fits = if prefix.is_empty() {
            true
        } else {
            scratch.clear();
            scratch.push_str(prefix);
            scratch.push_str(suffix);
            if est.estimate(&scratch) <= max_tokens {
                best_prefix_len = prefix.len();
                true
            } else {
                false
            }
        };
        if fits {
            lo = end_idx;
        } else {
            hi = end_idx - 1;
        }
    }
    if best_prefix_len == 0 {
        String::new()
    } else {
        scratch.clear();
        scratch.push_str(&text[..best_prefix_len]);
        scratch.push_str(suffix);
        scratch
    }
}

#[cfg(test)]
mod tests {
    use engram::CharTokenEstimator;

    use super::fit_to_token_budget;

    #[test]
    fn fit_to_token_budget_handles_whitespace_utf8_and_truncation() {
        let est = CharTokenEstimator;
        assert_eq!(fit_to_token_budget(&est, "     \n\t  ", 1), "");
        assert_eq!(fit_to_token_budget(&est, "", 10), "");
        assert_eq!(fit_to_token_budget(&est, "hello world", 0), "");

        let utf8 = "🦀".repeat(12);
        let fitted = fit_to_token_budget(&est, &utf8, 4);
        assert!(fitted.ends_with("..."));
        assert!(engram::TokenEstimator::estimate(&est, &fitted) <= 4);

        assert_eq!(fit_to_token_budget(&est, "abcdefghij", 1), "abcd");
    }
}
