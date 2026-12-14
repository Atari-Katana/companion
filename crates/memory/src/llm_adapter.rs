//! `engram::LlmClient` adapter over the shared `DreadnoughtClient`.
//!
//! 1. Responsibility: Bridges `jamjet-engram` extraction & consolidation calls to Dreadnought HTTP.
//! 2. Why it exists: Reuses our single transport, auth, and timeout configuration for memory tasks.
//! 3. Architectural boundaries: Service adapter implementing `engram::LlmClient`.
//! 4. Dependencies: `async-trait`, `jamjet-engram`, `serde_json`, `dreadnought-engine`.
//! 5. Relationships: Passed into `EngramMemoryService` for Stages 5 & 7.

use async_trait::async_trait;
use dreadnought_engine::{ChatPromptMessage, ChatRequest, DreadnoughtClient};
use engram::{LlmClient, MemoryError};
use serde_json::json;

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
            temperature: Some(0.0),
            max_completion_tokens: Some(1024),
            response_format: Some(json!({ "type": "json_object" })),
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

        let trimmed = res.content.trim();
        let json_slice = strip_markdown_json_fence(trimmed);
        serde_json::from_str::<serde_json::Value>(json_slice)
            .map_err(|e| MemoryError::Serialization(format!("invalid JSON from Dreadnought: {e}")))
    }
}

fn strip_markdown_json_fence(raw: &str) -> &str {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix("```json") {
        return rest.trim().strip_suffix("```").unwrap_or(rest).trim();
    }
    if let Some(rest) = s.strip_prefix("```") {
        return rest.trim().strip_suffix("```").unwrap_or(rest).trim();
    }
    s
}
