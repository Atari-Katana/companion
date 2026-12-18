//! OpenAI-compatible HTTP `EmbeddingProvider` over the shared `DreadnoughtClient` HTTP pool.
//!
//! 1. Responsibility: Sends `POST {base_url}/v1/embeddings` requests and decodes sorted float vectors.
//! 2. Why it exists: Allows `companion-memory` to offload embeddings to a local or remote embedding server.
//! 3. Architectural boundaries: Service/Transport adapter implementing `engram::EmbeddingProvider`.
//! 4. Dependencies: `async-trait`, `companion-core`, `companion-engine`, `jamjet-engram`, `serde_json`.
//! 5. Relationships: Wrapped by `HybridEmbedder` as the highest-priority remote/sidecar backend.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use companion_core::EngineConfig;
use companion_engine::{DreadnoughtClient, normalize_root_url};
use engram::{EmbeddingProvider, MemoryError};

use crate::error::MemoryServiceError;

const DEFAULT_EMBEDDING_DIMENSIONS: usize = 384;
const REQUEST_TIMEOUT_SECS: u64 = 30;

/// OpenAI-compatible `/v1/embeddings` client implementing [`engram::EmbeddingProvider`].
#[derive(Clone)]
pub struct HttpEmbeddingProvider {
    client: DreadnoughtClient,
    endpoint: String,
    model: Option<String>,
    api_key: Option<String>,
    dimensions: Arc<AtomicUsize>,
    infer_dimensions: bool,
}

impl HttpEmbeddingProvider {
    /// Creates an HTTP embedding provider targeting `{base_url}/v1/embeddings`.
    ///
    /// Trailing `/` and `/v1` segments are normalized so both `http://host:port` and
    /// `http://host:port/v1` resolve cleanly to `http://host:port/v1/embeddings`.
    /// Passing `dimensions == 0` defaults to `384` until the first server response updates it.
    pub fn new(
        base_url: impl Into<String>,
        model: Option<String>,
        api_key: Option<String>,
        dimensions: usize,
    ) -> Result<Self, MemoryServiceError> {
        let raw = base_url.into();
        let root = normalize_root_url(&raw);
        if root.is_empty() {
            return Err(MemoryServiceError::Engram(MemoryError::Embedding(
                "embedding base_url cannot be empty".to_owned(),
            )));
        }

        let clean_model = model.map(|m| m.trim().to_owned()).filter(|m| !m.is_empty());
        let clean_key = api_key
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty());

        let client = DreadnoughtClient::new(EngineConfig {
            base_url: root.clone(),
            api_key: clean_key.clone(),
            ..Default::default()
        })
        .map_err(|e| {
            MemoryServiceError::Engram(MemoryError::Embedding(format!(
                "failed to initialize HTTP embedding client: {e}"
            )))
        })?;

        let infer_dimensions = dimensions == 0;
        let initial_dims = if infer_dimensions {
            DEFAULT_EMBEDDING_DIMENSIONS
        } else {
            dimensions
        };

        Ok(Self {
            client,
            endpoint: format!("{root}/v1/embeddings"),
            model: clean_model,
            api_key: clean_key,
            dimensions: Arc::new(AtomicUsize::new(initial_dims)),
            infer_dimensions,
        })
    }

    /// Returns the normalized `/v1/embeddings` target URL.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Returns the optional configured model identifier.
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }
}

#[async_trait]
impl EmbeddingProvider for HttpEmbeddingProvider {
    async fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, MemoryError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }

        let mut payload = serde_json::json!({
            "input": texts,
        });
        if let Some(model) = &self.model {
            payload["model"] = serde_json::json!(model);
        }

        let timeout_secs = companion_core::tuning::current_tuning()
            .memory
            .http_embed_timeout_secs
            .max(REQUEST_TIMEOUT_SECS / 15);
        let mut req = self
            .client
            .reqwest_client()
            .post(&self.endpoint)
            .timeout(Duration::from_secs(timeout_secs))
            .json(&payload);
        if let Some(key) = &self.api_key {
            req = req.header("Authorization", format!("Bearer {key}"));
        }

        let resp = req
            .send()
            .await
            .map_err(|e| MemoryError::Embedding(format!("embedding HTTP request failed: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(MemoryError::Embedding(format!(
                "embedding server returned HTTP {status}: {err_body}"
            )));
        }

        let body = resp
            .json::<serde_json::Value>()
            .await
            .map_err(|e| MemoryError::Embedding(format!("invalid embedding JSON response: {e}")))?;

        let data = body
            .get("data")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                MemoryError::Embedding("embedding response missing 'data' array".to_owned())
            })?;

        let mut indexed: Vec<(u64, Vec<f32>)> = Vec::with_capacity(data.len());
        for (pos, item) in data.iter().enumerate() {
            let idx = item
                .get("index")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(pos as u64);
            let raw_vec = item
                .get("embedding")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| {
                    MemoryError::Embedding("embedding entry missing 'embedding' array".to_owned())
                })?;

            let mut vec = Vec::with_capacity(raw_vec.len());
            for val in raw_vec {
                let num = val.as_f64().ok_or_else(|| {
                    MemoryError::Embedding("embedding vector contains non-numeric entry".to_owned())
                })?;
                vec.push(num as f32);
            }
            indexed.push((idx, vec));
        }

        indexed.sort_by_key(|(idx, _)| *idx);
        if indexed.len() != texts.len() {
            return Err(MemoryError::Embedding(format!(
                "embedding count mismatch: sent {}, received {}",
                texts.len(),
                indexed.len()
            )));
        }

        let out: Vec<Vec<f32>> = indexed.into_iter().map(|(_, v)| v).collect();
        if let Some(first_len) = out.first().map(Vec::len).filter(|&n| n > 0)
            && self.infer_dimensions
        {
            self.dimensions.store(first_len, Ordering::Relaxed);
        }

        Ok(out)
    }

    fn dimensions(&self) -> usize {
        self.dimensions.load(Ordering::Relaxed)
    }
}

impl std::fmt::Debug for HttpEmbeddingProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpEmbeddingProvider")
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("dimensions", &self.dimensions.load(Ordering::Relaxed))
            .field("infer_dimensions", &self.infer_dimensions)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_v1_and_trailing_slashes() {
        let p1 = HttpEmbeddingProvider::new("http://127.0.0.1:1234", None, None, 384).unwrap();
        let p2 = HttpEmbeddingProvider::new("http://127.0.0.1:1234/v1/", None, None, 384).unwrap();
        let p3 = HttpEmbeddingProvider::new("http://127.0.0.1:1234/v1", None, None, 384).unwrap();
        assert_eq!(p1.endpoint(), "http://127.0.0.1:1234/v1/embeddings");
        assert_eq!(p2.endpoint(), "http://127.0.0.1:1234/v1/embeddings");
        assert_eq!(p3.endpoint(), "http://127.0.0.1:1234/v1/embeddings");
    }

    #[test]
    fn rejects_empty_base_url() {
        let err = HttpEmbeddingProvider::new("   ", None, None, 384).unwrap_err();
        assert!(err.to_string().contains("empty"));
    }

    #[test]
    fn debug_redacts_api_key() {
        let p = HttpEmbeddingProvider::new(
            "http://127.0.0.1:1234",
            Some("bge-small".into()),
            Some("sk-embed-secret-42".into()),
            384,
        )
        .unwrap();
        let dbg = format!("{p:?}");
        assert!(!dbg.contains("sk-embed-secret-42"));
        assert!(dbg.contains("[REDACTED]"));
    }
}
