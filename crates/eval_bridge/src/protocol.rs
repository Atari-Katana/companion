//! Wire protocol schemas, isolated runtime config builder, and UI event serialization.
//!
//! 1. Responsibility: Parses JSON RPC requests, formats replies, builds isolated `AppConfig`, and serializes `UiEvent`.
//! 2. Why it exists: Keeps `main.rs` and RPC handlers modular and comfortably below 500 lines.
//! 3. Architectural boundaries: Adapter layer for testing only; performs zero production state mutations outside temp dirs.
//! 4. Dependencies: `companion-core`, `companion-ui`, `serde`, `serde_json`, `chrono`.
//! 5. Relationships: Shared by `handlers_conv.rs`, `handlers_cognitive.rs`, and `main.rs`.

use std::path::PathBuf;
use std::str::FromStr;

use companion_core::{AppConfig, StorageConfig, VerifyConfig};
use companion_ui::UiEvent;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Inbound NDJSON RPC request received on `stdin`.
#[derive(Debug, Deserialize)]
pub(crate) struct RpcRequest {
    pub id: Value,
    pub op: String,
    #[serde(default)]
    pub params: Value,
}

/// Outbound NDJSON RPC response written to `stdout`.
#[derive(Debug, Serialize)]
pub(crate) struct RpcResponse {
    pub id: Value,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl RpcResponse {
    pub(crate) fn success(id: Value, data: Value) -> Self {
        Self {
            id,
            ok: true,
            data: Some(data),
            error: None,
        }
    }

    pub(crate) fn failure(id: Value, error: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            data: None,
            error: Some(error.into()),
        }
    }
}

/// Startup parameters configuring a completely isolated `AppRuntime` directory.
#[derive(Debug, Deserialize)]
pub(crate) struct StartParams {
    pub data_dir: PathBuf,
    pub dreadnought_url: String,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub max_context_tokens: Option<usize>,
    #[serde(default)]
    pub request_timeout_secs: Option<u64>,
    #[serde(default)]
    pub stream_idle_timeout_secs: Option<u64>,
    #[serde(default)]
    pub verify_enabled_by_default: Option<bool>,
    #[serde(default)]
    pub verify_max_questions: Option<usize>,
    #[serde(default)]
    pub verify_max_tokens_per_step: Option<u32>,
}

/// Constructs an isolated [`AppConfig`] rooted exclusively inside `params.data_dir`.
pub(crate) fn build_isolated_config(params: &StartParams) -> Result<AppConfig, String> {
    if params.data_dir.as_os_str().is_empty() {
        return Err("data_dir must not be empty".to_owned());
    }
    std::fs::create_dir_all(&params.data_dir)
        .map_err(|e| format!("failed to create isolated data_dir: {e}"))?;

    let mut cfg = AppConfig {
        storage: StorageConfig {
            database_path: params.data_dir.join("companion.db"),
            busy_timeout_ms: 5000,
        },
        library_dir: params.data_dir.join("library"),
        ..AppConfig::default()
    };
    cfg.typography.fonts_dir = params.data_dir.join("fonts");
    cfg.engine.base_url = params.dreadnought_url.clone();
    cfg.engine.model_id.clone_from(&params.model_id);
    cfg.engine.max_context_tokens = params.max_context_tokens;
    if let Some(secs) = params.request_timeout_secs {
        cfg.engine.request_timeout_secs = secs;
    }
    if let Some(secs) = params.stream_idle_timeout_secs {
        cfg.engine.stream_idle_timeout_secs = secs;
    }
    cfg.verify = VerifyConfig {
        enabled_by_default: params
            .verify_enabled_by_default
            .unwrap_or(cfg.verify.enabled_by_default),
        max_questions: params
            .verify_max_questions
            .unwrap_or(cfg.verify.max_questions),
        max_evidence_per_question: cfg.verify.max_evidence_per_question,
        max_tokens_per_step: params
            .verify_max_tokens_per_step
            .unwrap_or(cfg.verify.max_tokens_per_step),
    };
    Ok(cfg)
}

/// Parses a strongly typed UUID newtype from an optional JSON field.
pub(crate) fn parse_id_field<T>(params: &Value, key: &str) -> Result<T, String>
where
    T: FromStr,
    <T as FromStr>::Err: std::fmt::Display,
{
    let raw = params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string parameter '{key}'"))?;
    raw.parse::<T>()
        .map_err(|e| format!("invalid '{key}' value '{raw}': {e}"))
}

/// Serializes any [`UiEvent`] variant into a uniform JSON envelope with explicit `kind`.
pub(crate) fn serialize_ui_event(seq: u64, ev: UiEvent) -> Value {
    let ts_ms = chrono::Utc::now().timestamp_millis();
    let payload = match ev {
        UiEvent::Hydrated {
            persona_name,
            conversations,
            active_conversation,
            messages,
        } => json!({
            "kind": "Hydrated",
            "persona_name": persona_name,
            "active_conversation": active_conversation,
            "conversations": conversations,
            "messages": messages,
        }),
        UiEvent::ConversationsUpdated {
            persona_id,
            conversations,
            active_conversation,
        } => json!({
            "kind": "ConversationsUpdated",
            "persona_id": persona_id,
            "active_conversation": active_conversation,
            "conversations": conversations,
        }),
        UiEvent::TypographyUpdated { warnings, .. } => json!({
            "kind": "TypographyUpdated",
            "warnings": warnings,
        }),
        UiEvent::MessageAdded(msg) => json!({
            "kind": "MessageAdded",
            "conversation_id": msg.conversation_id,
            "message_id": msg.id,
            "message": msg,
        }),
        UiEvent::TurnStarted {
            conversation_id,
            message_id,
            turn_id,
        } => json!({
            "kind": "TurnStarted",
            "conversation_id": conversation_id,
            "message_id": message_id,
            "turn_id": turn_id,
        }),
        UiEvent::StreamContentDelta {
            conversation_id,
            message_id,
            turn_id,
            delta,
        } => json!({
            "kind": "StreamContentDelta",
            "conversation_id": conversation_id,
            "message_id": message_id,
            "turn_id": turn_id,
            "delta": delta,
        }),
        UiEvent::StreamReasoningDelta {
            conversation_id,
            message_id,
            turn_id,
            delta,
        } => json!({
            "kind": "StreamReasoningDelta",
            "conversation_id": conversation_id,
            "message_id": message_id,
            "turn_id": turn_id,
            "delta": delta,
        }),
        UiEvent::StreamFinished {
            conversation_id,
            message_id,
            turn_id,
            final_content,
            final_reasoning,
            token_count,
        } => json!({
            "kind": "StreamFinished",
            "conversation_id": conversation_id,
            "message_id": message_id,
            "turn_id": turn_id,
            "final_content": final_content,
            "final_reasoning": final_reasoning,
            "token_count": token_count,
        }),
        UiEvent::StreamCancelled {
            conversation_id,
            message_id,
            turn_id,
            final_content,
            final_reasoning,
        } => json!({
            "kind": "StreamCancelled",
            "conversation_id": conversation_id,
            "message_id": message_id,
            "turn_id": turn_id,
            "final_content": final_content,
            "final_reasoning": final_reasoning,
        }),
        UiEvent::StreamError {
            conversation_id,
            message_id,
            turn_id,
            final_content,
            final_reasoning,
            error,
        } => json!({
            "kind": "StreamError",
            "conversation_id": conversation_id,
            "message_id": message_id,
            "turn_id": turn_id,
            "final_content": final_content,
            "final_reasoning": final_reasoning,
            "error": error,
        }),
        UiEvent::EngineStatus {
            state,
            model_id,
            latency_ms,
            error_summary,
        } => json!({
            "kind": "EngineStatus",
            "state": state,
            "model_id": model_id,
            "latency_ms": latency_ms,
            "error_summary": error_summary,
        }),
        UiEvent::PersonasUpdated {
            personas,
            active_persona,
            emotion,
            fact_count,
        } => json!({
            "kind": "PersonasUpdated",
            "personas": personas,
            "active_persona": active_persona,
            "emotion": emotion,
            "fact_count": fact_count,
        }),
        UiEvent::EmotionStateUpdated(emotion) => json!({
            "kind": "EmotionStateUpdated",
            "emotion": emotion,
        }),
        UiEvent::MemoryFactsUpdated {
            persona_id,
            fact_count,
        } => json!({
            "kind": "MemoryFactsUpdated",
            "persona_id": persona_id,
            "fact_count": fact_count,
        }),
        UiEvent::LibraryFilesUpdated(files) => json!({
            "kind": "LibraryFilesUpdated",
            "count": files.len(),
        }),
        UiEvent::VerificationSettingChanged(enabled) => json!({
            "kind": "VerificationSettingChanged",
            "enabled": enabled,
        }),
        UiEvent::VerificationProgress {
            conversation_id,
            message_id,
            turn_id,
            stage,
        } => json!({
            "kind": "VerificationProgress",
            "conversation_id": conversation_id,
            "message_id": message_id,
            "turn_id": turn_id,
            "stage": stage,
        }),
        UiEvent::VerificationReportReady {
            conversation_id,
            message_id,
            turn_id,
            report,
        } => json!({
            "kind": "VerificationReportReady",
            "conversation_id": conversation_id,
            "message_id": message_id,
            "turn_id": turn_id,
            "report": report,
        }),
        UiEvent::CalendarUpdated {
            events,
            tasks,
            routines,
        } => json!({
            "kind": "CalendarUpdated",
            "events_count": events.len(),
            "tasks_count": tasks.len(),
            "routines_count": routines.len(),
        }),
        UiEvent::ToolsSettingChanged(enabled) => json!({
            "kind": "ToolsSettingChanged",
            "enabled": enabled,
        }),
        UiEvent::ToolExecutionUpdated(rec) => json!({
            "kind": "ToolExecutionUpdated",
            "record": rec,
        }),
        UiEvent::SignalsUpdated {
            signals,
            toast_signal,
            ..
        } => json!({
            "kind": "SignalsUpdated",
            "count": signals.len(),
            "toast_signal": toast_signal,
        }),
    };
    json!({
        "seq": seq,
        "ts_ms": ts_ms,
        "event": payload,
    })
}
