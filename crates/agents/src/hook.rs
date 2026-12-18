//! Rig `AgentHook` enforcing tool permissions, argument redaction, SQLite audit, and live UI updates.
//!
//! 1. Responsibility: Gates `ToolDispatch`, strips secrets from displayed JSON args, and persists `ToolExecutionRecord`.
//! 2. Why it exists: Guarantees bounded safe execution and real-time visibility without swallowing tool errors.
//! 3. Architectural boundaries: Bridges Rig hook callbacks to `ToolRepository` and an async `mpsc::Sender`.
//! 4. Dependencies: `rig-agent`, `rig-core`, `serde_json`, `chrono`, `tokio`, `companion-{core,storage}`.
//! 5. Relationships: Attached to every `AgentBuilder` inside `crates/agents/src/runner.rs`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::Utc;
use companion_core::{MessageId, ToolExecutionId, ToolExecutionRecord, ToolExecutionStatus};
use companion_storage::ToolRepository;
use rig_agent::agent::{
    AgentHook, DispatchAction, DispatchEvent, HookContext, OutcomeAction, OutcomeEvent,
    StepEventKind,
};
use rig_core::effect::{EffectId, EffectKind};
use rig_core::error::{ErrorKind, ErrorReport};
use serde_json::Value;
use tokio::sync::mpsc;

const MAX_RESULT_CHARS: usize = 600;
const MAX_ARGS_CHARS: usize = 400;

/// Redacts sensitive JSON keys (tokens, keys, passwords, secrets) and truncates long payloads cleanly.
#[must_use]
pub fn sanitize_args_json(raw: &str) -> String {
    let trimmed = raw.trim();
    let sanitized = match serde_json::from_str::<Value>(trimmed) {
        Ok(mut val) => {
            redact_value(&mut val);
            val.to_string()
        }
        Err(_) => return "[REDACTED: malformed JSON args]".to_owned(),
    };
    truncate_chars(&sanitized, MAX_ARGS_CHARS)
}

fn redact_value(val: &mut Value) {
    match val {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                let lower = k.to_ascii_lowercase();
                if lower.contains("token")
                    || lower.contains("secret")
                    || lower.contains("password")
                    || lower.contains("api_key")
                    || lower.contains("authorization")
                {
                    *v = Value::String("[REDACTED]".to_owned());
                } else {
                    redact_value(v);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_value(item);
            }
        }
        Value::String(s) => {
            *s = redact_plain_secrets(s);
        }
        _ => {}
    }
}

/// Redacts JSON keys or inline bearer/API-key/credential substrings before truncating for UI/storage.
#[must_use]
pub fn sanitize_output_text(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if let Ok(mut val) = serde_json::from_str::<Value>(trimmed) {
        redact_value(&mut val);
        return truncate_chars(&val.to_string(), max_chars);
    }
    truncate_chars(&redact_plain_secrets(raw), max_chars)
}

fn redact_plain_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut tokens = input.split_inclusive(char::is_whitespace).peekable();
    let mut redact_next = false;
    while let Some(seg) = tokens.next() {
        let trimmed = seg.trim_end();
        let ws = &seg[trimmed.len()..];
        if redact_next {
            out.push_str("[REDACTED]");
            out.push_str(ws);
            redact_next = false;
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower == "bearer" && tokens.peek().is_some() {
            out.push_str(trimmed);
            out.push_str(ws);
            redact_next = true;
            continue;
        }
        if let Some((k, _)) = trimmed.split_once('=')
            && is_sensitive_key(k)
        {
            out.push_str(k);
            out.push_str("=[REDACTED]");
            out.push_str(ws);
            continue;
        }
        if let Some((k, _)) = trimmed.split_once(':')
            && is_sensitive_key(k)
        {
            out.push_str(k);
            out.push_str(":[REDACTED]");
            out.push_str(ws);
            continue;
        }
        if lower.starts_with("sk-") && trimmed.len() >= 8 {
            out.push_str("[REDACTED]");
            out.push_str(ws);
            continue;
        }
        out.push_str(seg);
    }
    out
}

fn is_sensitive_key(k: &str) -> bool {
    let lower = k
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .to_ascii_lowercase();
    lower.contains("token")
        || lower.contains("secret")
        || lower.contains("password")
        || lower.contains("api_key")
        || lower.contains("authorization")
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

#[derive(Debug)]
struct ActiveCall {
    record: ToolExecutionRecord,
    started_at: Instant,
}

/// Rig hook that enforces `allowed_tools` + `max_tool_calls`, records SQLite provenance, and streams live cards.
#[derive(Clone)]
pub struct TelemetryPermissionHook {
    message_id: MessageId,
    allowed_tools: Arc<HashSet<String>>,
    max_tool_calls: usize,
    tool_repo: ToolRepository,
    updates_tx: Option<mpsc::Sender<ToolExecutionRecord>>,
    state: Arc<Mutex<HookState>>,
}

#[derive(Default)]
struct HookState {
    dispatched_count: usize,
    in_flight: HashMap<EffectId, ActiveCall>,
    recorded: Vec<ToolExecutionRecord>,
}

impl TelemetryPermissionHook {
    /// Creates a new hook tied to assistant message `message_id`.
    #[must_use]
    pub fn new(
        message_id: MessageId,
        allowed_tools: HashSet<String>,
        max_tool_calls: usize,
        tool_repo: ToolRepository,
        updates_tx: Option<mpsc::Sender<ToolExecutionRecord>>,
    ) -> Self {
        Self {
            message_id,
            allowed_tools: Arc::new(allowed_tools),
            max_tool_calls: max_tool_calls.max(1),
            tool_repo,
            updates_tx,
            state: Arc::new(Mutex::new(HookState::default())),
        }
    }

    /// Returns all completed, failed, or denied tool execution records observed in this run.
    #[must_use]
    pub fn snapshot_records(&self) -> Vec<ToolExecutionRecord> {
        self.state
            .lock()
            .map(|g| g.recorded.clone())
            .unwrap_or_default()
    }

    /// Finalizes any in-flight tool execution records on cancellation, timeout, or prompt error.
    pub async fn finalize_in_flight(&self, reason: &str) {
        let pending = {
            let Ok(mut guard) = self.state.lock() else {
                return;
            };
            let drained: Vec<_> = guard.in_flight.drain().map(|(_, v)| v).collect();
            let err_msg = truncate_chars(reason, MAX_RESULT_CHARS);
            let mut finalized = Vec::with_capacity(drained.len());
            for active in drained {
                let mut rec = active.record;
                rec.duration_ms = Some(
                    i64::try_from(active.started_at.elapsed().as_millis()).unwrap_or(i64::MAX),
                );
                rec.status = ToolExecutionStatus::Failed;
                rec.error_text = Some(err_msg.clone());
                guard.recorded.push(rec.clone());
                finalized.push(rec);
            }
            finalized
        };

        for rec in pending {
            if let Some(ref tx) = self.updates_tx {
                let _ = tx.try_send(rec.clone());
            }
            if let Err(err) = self.tool_repo.upsert_execution(&rec).await {
                tracing::warn!(tool = %rec.tool_name, error = %err, "failed to finalize in-flight tool record");
            }
        }
    }

    async fn emit_and_persist(&self, rec: ToolExecutionRecord) {
        if let Err(err) = self.tool_repo.upsert_execution(&rec).await {
            tracing::warn!(tool = %rec.tool_name, error = %err, "failed to persist tool execution record");
        }
        if let Some(ref tx) = self.updates_tx {
            let _ = tx.send(rec).await;
        }
    }
}

impl AgentHook for TelemetryPermissionHook {
    fn observes(&self, kind: StepEventKind) -> bool {
        matches!(kind, StepEventKind::ToolDispatch)
    }

    async fn on_dispatch(&self, _ctx: &HookContext, event: DispatchEvent<'_>) -> DispatchAction {
        let EffectKind::ToolCall { name, args } = event.kind else {
            return DispatchAction::Proceed;
        };
        let sanitized_args = sanitize_args_json(args);
        let denial_reason = {
            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(_) => {
                    return DispatchAction::Deny(ErrorReport::new(
                        ErrorKind::Internal,
                        "hook mutex poisoned",
                    ));
                }
            };
            if !self.allowed_tools.contains(name.as_str()) {
                Some(format!("tool `{name}` is not permitted for this agent"))
            } else if guard.dispatched_count >= self.max_tool_calls {
                Some(format!(
                    "tool budget exceeded (max {} tool calls)",
                    self.max_tool_calls
                ))
            } else {
                guard.dispatched_count += 1;
                let rec = ToolExecutionRecord {
                    id: ToolExecutionId::new(),
                    message_id: self.message_id,
                    tool_name: name.to_string(),
                    sanitized_args_json: sanitized_args.clone(),
                    result_summary: None,
                    error_text: None,
                    duration_ms: None,
                    status: ToolExecutionStatus::Running,
                    created_at: Utc::now(),
                };
                guard.in_flight.insert(
                    event.id,
                    ActiveCall {
                        record: rec.clone(),
                        started_at: Instant::now(),
                    },
                );
                None
            }
        };

        if let Some(reason) = denial_reason {
            let denied = ToolExecutionRecord {
                id: ToolExecutionId::new(),
                message_id: self.message_id,
                tool_name: name.to_string(),
                sanitized_args_json: sanitized_args,
                result_summary: None,
                error_text: Some(reason.clone()),
                duration_ms: Some(0),
                status: ToolExecutionStatus::Denied,
                created_at: Utc::now(),
            };
            if let Ok(mut guard) = self.state.lock() {
                guard.recorded.push(denied.clone());
            }
            self.emit_and_persist(denied).await;
            return DispatchAction::Deny(ErrorReport::new(ErrorKind::Denied, reason));
        }

        let running = {
            self.state
                .lock()
                .ok()
                .and_then(|g| g.in_flight.get(&event.id).map(|c| c.record.clone()))
        };
        if let Some(rec) = running {
            self.emit_and_persist(rec).await;
        }
        DispatchAction::Proceed
    }

    async fn on_outcome(&self, _ctx: &HookContext, event: OutcomeEvent<'_>) -> OutcomeAction {
        let Some(active) = self
            .state
            .lock()
            .ok()
            .and_then(|mut g| g.in_flight.remove(&event.id))
        else {
            return OutcomeAction::Proceed;
        };

        let elapsed_ms = i64::try_from(active.started_at.elapsed().as_millis()).unwrap_or(i64::MAX);
        let mut rec = active.record;
        rec.duration_ms = Some(elapsed_ms);

        match (&event.outcome, event.tool_result()) {
            (_, Some(tool_res)) if tool_res.is_error() => {
                rec.status = ToolExecutionStatus::Failed;
                let msg = tool_res
                    .error()
                    .map(|e| e.to_string())
                    .or_else(|| tool_res.output().as_text().map(str::to_owned))
                    .unwrap_or_else(|| "tool execution failed".to_owned());
                rec.error_text = Some(sanitize_output_text(&msg, MAX_RESULT_CHARS));
            }
            (_, Some(tool_res)) if tool_res.is_refused() => {
                rec.status = ToolExecutionStatus::Denied;
                let msg = tool_res
                    .refusal()
                    .map(|e| e.to_string())
                    .or_else(|| tool_res.output().as_text().map(str::to_owned))
                    .unwrap_or_else(|| "tool refused request".to_owned());
                rec.error_text = Some(sanitize_output_text(&msg, MAX_RESULT_CHARS));
            }
            (Ok(_), Some(tool_res)) => {
                rec.status = ToolExecutionStatus::Completed;
                let out_str = tool_res
                    .output()
                    .as_text()
                    .map(str::to_owned)
                    .or_else(|| tool_res.output().as_json().map(ToString::to_string))
                    .unwrap_or_else(|| "(ok)".to_owned());
                rec.result_summary = Some(sanitize_output_text(&out_str, MAX_RESULT_CHARS));
            }
            (Err(report), _) => {
                rec.status = ToolExecutionStatus::Failed;
                rec.error_text = Some(sanitize_output_text(&report.to_string(), MAX_RESULT_CHARS));
            }
            (Ok(_), None) => {
                rec.status = ToolExecutionStatus::Completed;
                rec.result_summary = Some("(ok)".to_owned());
            }
        }

        if let Ok(mut guard) = self.state.lock() {
            guard.recorded.push(rec.clone());
        }
        self.emit_and_persist(rec).await;
        OutcomeAction::Proceed
    }
}

#[cfg(test)]
mod tests {
    use super::sanitize_output_text;

    #[test]
    fn sanitize_output_text_redacts_json_and_inline_secrets() {
        let json_out = sanitize_output_text(r#"{"ok":true,"api_key":"sk-live-secret-123"}"#, 600);
        assert!(!json_out.contains("sk-live-secret-123"));
        assert!(json_out.contains("[REDACTED]"));

        let err_out = sanitize_output_text(
            "HTTP failed with Authorization: Bearer secret_tok_77 and sk-inline-99999 token=abc",
            600,
        );
        assert!(!err_out.contains("secret_tok_77"));
        assert!(!err_out.contains("sk-inline-99999"));
        assert!(!err_out.contains("=abc"));
        assert!(err_out.contains("[REDACTED]"));
    }
}
