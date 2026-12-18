//! `engram::LlmClient` adapter over the shared `DreadnoughtClient`.
//!
//! 1. Responsibility: Bridges `jamjet-engram` extraction & consolidation calls to Dreadnought HTTP.
//! 2. Why it exists: Reuses our single transport, auth, and timeout configuration for memory tasks.
//! 3. Architectural boundaries: Service adapter implementing `engram::LlmClient`.
//! 4. Dependencies: `async-trait`, `jamjet-engram`, `serde_json`, `companion-engine`.
//! 5. Relationships: Passed into `EngramMemoryService` for Stages 5 & 7.

use async_trait::async_trait;
use companion_engine::{
    ChatPromptMessage, ChatRequest, DreadnoughtClient, default_chat_stop_sequences,
};
use engram::{LlmClient, MemoryError};

/// `engram::LlmClient` implementation backed by [`DreadnoughtClient`].
#[derive(Debug, Clone)]
pub struct DreadnoughtLlmAdapter {
    client: DreadnoughtClient,
    model_id: Option<String>,
}

impl DreadnoughtLlmAdapter {
    /// Creates an adapter targeting `client` and optional explicit `model_id`.
    #[must_use]
    pub fn new(client: DreadnoughtClient, model_id: Option<String>) -> Self {
        Self { client, model_id }
    }
}

#[async_trait]
impl LlmClient for DreadnoughtLlmAdapter {
    async fn complete(&self, system: &str, user: &str) -> Result<String, MemoryError> {
        let req = ChatRequest {
            model: self.model_id.clone(),
            temperature: Some(0.1),
            max_completion_tokens: Some(768),
            stop: default_chat_stop_sequences(),
            ..ChatRequest::new(vec![
                ChatPromptMessage {
                    role: "system".to_owned(),
                    content: system.to_owned(),
                },
                ChatPromptMessage {
                    role: "user".to_owned(),
                    content: user.to_owned(),
                },
            ])
        };
        let res = self
            .client
            .chat_complete(req)
            .await
            .map_err(|e| MemoryError::Database(format!("Dreadnought LLM error: {e}")))?;
        Ok(res.content)
    }

    async fn structured_output(
        &self,
        system: &str,
        user: &str,
    ) -> Result<serde_json::Value, MemoryError> {
        let req = ChatRequest {
            model: self.model_id.clone(),
            temperature: Some(0.1),
            max_completion_tokens: Some(1536),
            stop: default_chat_stop_sequences(),
            ..ChatRequest::new(vec![
                ChatPromptMessage {
                    role: "system".to_owned(),
                    content: system.to_owned(),
                },
                ChatPromptMessage {
                    role: "user".to_owned(),
                    content: user.to_owned(),
                },
            ])
        };
        let res = self
            .client
            .chat_complete(req)
            .await
            .map_err(|e| MemoryError::Database(format!("Dreadnought LLM error: {e}")))?;

        extract_json_value(&res.content)
    }
}

fn extract_json_value(raw: &str) -> Result<serde_json::Value, MemoryError> {
    let trimmed = raw.trim();
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return Ok(val);
    }

    // Check markdown fenced blocks (```json, ```JSON, single-line ```{...}```, or plain ```).
    let mut rest = trimmed;
    while let Some(fence_start) = rest.find("```") {
        let after_fence = &rest[fence_start + 3..];
        let body_start = match after_fence.find('\n') {
            Some(nl) => {
                let first_line = after_fence[..nl].trim();
                if first_line.starts_with('{') || first_line.starts_with('[') {
                    0
                } else {
                    nl + 1
                }
            }
            None => 0,
        };
        let after_tag = &after_fence[body_start..];
        if let Some(fence_end) = after_tag.find("```") {
            let candidate = after_tag[..fence_end].trim();
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(candidate) {
                return Ok(val);
            }
            rest = &after_tag[fence_end + 3..];
        } else {
            let candidate = after_tag.trim();
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(candidate) {
                return Ok(val);
            }
            break;
        }
    }

    // String-literal-aware balanced {...} / [...] extraction, preferring structured objects over
    // inline prose brackets such as `[1]`.
    let mut first_valid: Option<serde_json::Value> = None;
    let mut first_object: Option<serde_json::Value> = None;
    for (idx, ch) in trimmed.char_indices() {
        if (ch == '{' || ch == '[')
            && let Some(end_idx) = find_balanced_json_end(trimmed, idx)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&trimmed[idx..=end_idx])
        {
            if let Some(obj) = val.as_object() {
                if ["facts", "category", "claims", "discrepancies", "questions"]
                    .iter()
                    .any(|k| obj.contains_key(*k))
                {
                    return Ok(val);
                }
                if first_object.is_none() {
                    first_object = Some(val);
                    continue;
                }
            }
            if first_valid.is_none() {
                first_valid = Some(val);
            }
        }
    }
    if let Some(obj) = first_object {
        return Ok(obj);
    }
    if let Some(val) = first_valid {
        return Ok(val);
    }

    Err(MemoryError::Serialization(
        "invalid JSON from Dreadnought: no valid JSON object or array found".to_owned(),
    ))
}

fn find_balanced_json_end(s: &str, start: usize) -> Option<usize> {
    let mut depth = 0_usize;
    let mut in_string = false;
    let mut escape = false;

    for (rel_idx, ch) in s[start..].char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' | '[' => depth += 1,
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(start + rel_idx);
                }
            }
            _ => {}
        }
    }
    None
}
