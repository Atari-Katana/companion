//! Embedding providers for `companion-memory`: deterministic lexical hashing and hybrid routing.
//!
//! 1. Responsibility: Provides `DeterministicLexicalEmbedder` and `HybridEmbedder` (HTTP -> BGE -> lexical).
//! 2. Why it exists: Supports both zero-dependency CPU hashing and semantic neural embeddings with bounded caching.
//! 3. Architectural boundaries: Service embedding layer implementing `engram::EmbeddingProvider`.
//! 4. Dependencies: `async-trait`, `jamjet-engram`, `std::sync::Mutex`.
//! 5. Relationships: Passed into `EngramMemoryService` and swappable behind `engram::EmbeddingProvider`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use engram::{EmbeddingProvider, MemoryError};

use crate::bge_embedder::BgeSmallEmbedder;
use crate::http_embedder::HttpEmbeddingProvider;

const EMBEDDING_CACHE_CAPACITY: usize = 64;

/// Pure-CPU deterministic feature-hashing lexical embedder (256 dimensions by default).
#[derive(Debug, Clone)]
pub struct DeterministicLexicalEmbedder {
    dims: usize,
}

impl Default for DeterministicLexicalEmbedder {
    fn default() -> Self {
        Self::new(256)
    }
}

impl DeterministicLexicalEmbedder {
    /// Creates a lexical embedder producing vectors of length `dims` (minimum 32).
    #[must_use]
    pub fn new(dims: usize) -> Self {
        Self { dims: dims.max(32) }
    }

    /// Computes a deterministic L2-normalized embedding synchronously for `text`.
    #[must_use]
    pub fn embed_one(&self, text: &str) -> Vec<f32> {
        let mut vec = vec![0.0_f32; self.dims];
        if text.trim().is_empty() {
            return vec;
        }
        let lower = text.to_lowercase();

        // Word unigrams (including 1-char tokens like "C") + Unicode char trigrams + bigrams.
        let mut prev_tok: Option<&str> = None;
        let mut bigram_buf: Vec<u8> = Vec::with_capacity(64);
        for tok in lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
        {
            add_feature(&mut vec, tok.as_bytes(), 1.5);
            if tok.is_ascii() {
                for tri in tok.as_bytes().windows(3) {
                    add_feature(&mut vec, tri, 0.5);
                }
            } else {
                let mut win = ['\0'; 3];
                let mut count = 0_usize;
                for ch in tok.chars() {
                    if count < 3 {
                        win[count] = ch;
                        count += 1;
                    } else {
                        win[0] = win[1];
                        win[1] = win[2];
                        win[2] = ch;
                    }
                    if count == 3 {
                        let mut buf = [0_u8; 12];
                        let mut len = 0;
                        for &c in &win {
                            let encoded = c.encode_utf8(&mut buf[len..]);
                            len += encoded.len();
                        }
                        add_feature(&mut vec, &buf[..len], 0.5);
                    }
                }
            }
            if let Some(prev) = prev_tok {
                bigram_buf.clear();
                bigram_buf.extend_from_slice(prev.as_bytes());
                bigram_buf.push(b' ');
                bigram_buf.extend_from_slice(tok.as_bytes());
                add_feature(&mut vec, &bigram_buf, 1.2);
            }
            prev_tok = Some(tok);
        }

        let norm = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            for x in &mut vec {
                *x /= norm;
            }
        }
        vec
    }
}

fn add_feature(vec: &mut [f32], bytes: &[u8], weight: f32) {
    let h = fnv1a_64(bytes);
    let idx = (h as usize) % vec.len();
    let sign = if (h >> 63) == 0 { 1.0_f32 } else { -1.0_f32 };
    vec[idx] += sign * weight;
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[async_trait]
impl EmbeddingProvider for DeterministicLexicalEmbedder {
    async fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, MemoryError> {
        Ok(texts.iter().map(|t| self.embed_one(t)).collect())
    }

    fn dimensions(&self) -> usize {
        self.dims
    }
}

#[derive(Debug, Clone)]
enum EmbedderBackend {
    Http(HttpEmbeddingProvider),
    Bge(BgeSmallEmbedder),
    Lexical(DeterministicLexicalEmbedder),
}

impl EmbedderBackend {
    const fn name(&self) -> &'static str {
        match self {
            Self::Http(_) => "http",
            Self::Bge(_) => "bge-small-en-v1.5",
            Self::Lexical(_) => "lexical",
        }
    }

    fn dimensions(&self) -> usize {
        match self {
            Self::Http(p) => p.dimensions(),
            Self::Bge(p) => p.dimensions(),
            Self::Lexical(p) => p.dimensions(),
        }
    }

    async fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, MemoryError> {
        match self {
            Self::Http(p) => p.embed(texts).await,
            Self::Bge(p) => p.embed(texts).await,
            Self::Lexical(p) => p.embed(texts).await,
        }
    }
}

#[derive(Debug, Default)]
struct CacheState {
    entries: HashMap<String, Vec<f32>>,
    order: VecDeque<String>,
}

impl CacheState {
    fn get_and_touch(&mut self, key: &str) -> Option<Vec<f32>> {
        let vec = self.entries.get(key)?.clone();
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key.to_owned());
        Some(vec)
    }

    fn insert(&mut self, key: String, value: Vec<f32>, capacity: usize) {
        let cap = capacity.max(1);
        if self.entries.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
            self.order.push_back(key.clone());
            self.entries.insert(key, value);
            return;
        }
        while self.entries.len() >= cap {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, value);
    }
}

/// Hybrid embedding router (`HTTP -> local BGE-small-en-v1.5 -> lexical`) with a 64-entry LRU cache.
#[derive(Debug, Clone)]
pub struct HybridEmbedder {
    backend: EmbedderBackend,
    cache: Arc<Mutex<CacheState>>,
}

impl HybridEmbedder {
    fn new(backend: EmbedderBackend) -> Self {
        Self {
            backend,
            cache: Arc::new(Mutex::new(CacheState::default())),
        }
    }

    /// Selects the highest-priority available backend:
    /// 1) `http_url` or `COMPANION_EMBEDDING_URL` environment variable,
    /// 2) locally cached `bge-small-en-v1.5` ONNX weights,
    /// 3) zero-dependency `DeterministicLexicalEmbedder`.
    #[must_use]
    pub fn auto_detect(http_url: Option<String>) -> Self {
        let env_url = std::env::var("COMPANION_EMBEDDING_URL").ok();
        let resolved_url = http_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| env_url.as_deref().map(str::trim).filter(|s| !s.is_empty()));

        if let Some(url) = resolved_url {
            let model = std::env::var("COMPANION_EMBEDDING_MODEL")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let api_key = std::env::var("COMPANION_EMBEDDING_API_KEY")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            if let Ok(provider) = HttpEmbeddingProvider::new(url, model, api_key, 384) {
                return Self::with_http(provider);
            }
        }

        if let Some(bge) = BgeSmallEmbedder::discover_cached() {
            return Self::with_bge(bge);
        }

        Self::lexical_only()
    }

    /// Constructs a [`HybridEmbedder`] backed by [`DeterministicLexicalEmbedder`].
    #[must_use]
    pub fn lexical_only() -> Self {
        Self::new(EmbedderBackend::Lexical(
            DeterministicLexicalEmbedder::default(),
        ))
    }

    /// Constructs a [`HybridEmbedder`] backed by [`HttpEmbeddingProvider`].
    #[must_use]
    pub fn with_http(provider: HttpEmbeddingProvider) -> Self {
        Self::new(EmbedderBackend::Http(provider))
    }

    /// Constructs a [`HybridEmbedder`] backed by [`BgeSmallEmbedder`].
    #[must_use]
    pub fn with_bge(provider: BgeSmallEmbedder) -> Self {
        Self::new(EmbedderBackend::Bge(provider))
    }

    /// Returns the active backend identifier (`"http"`, `"bge-small-en-v1.5"`, or `"lexical"`).
    #[must_use]
    pub const fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    /// Embeds a single text using the bounded normalized cache and active backend.
    pub async fn embed_one(&self, text: &str) -> Result<Vec<f32>, MemoryError> {
        let mut vecs = self.embed(&[text]).await?;
        vecs.pop()
            .ok_or_else(|| MemoryError::Embedding("empty embedding returned".to_owned()))
    }
}

#[async_trait]
impl EmbeddingProvider for HybridEmbedder {
    async fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, MemoryError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }

        let mut results: Vec<Option<Vec<f32>>> = vec![None; texts.len()];
        let mut miss_keys: Vec<String> = Vec::new();
        let mut miss_counts: Vec<usize> = Vec::new();
        let mut miss_index_by_key: HashMap<String, usize> = HashMap::new();
        let mut slot_to_miss: Vec<(usize, usize)> = Vec::new();

        let mut cache_hits = 0_u64;
        {
            let mut guard = self
                .cache
                .lock()
                .map_err(|e| MemoryError::Embedding(format!("embedding cache poisoned: {e}")))?;
            for (slot, &raw) in texts.iter().enumerate() {
                let key = raw.trim().to_owned();
                if let Some(hit) = guard.get_and_touch(&key) {
                    results[slot] = Some(hit);
                    cache_hits += 1;
                } else if let Some(&miss_idx) = miss_index_by_key.get(&key) {
                    miss_counts[miss_idx] += 1;
                    slot_to_miss.push((slot, miss_idx));
                } else {
                    let miss_idx = miss_keys.len();
                    if texts.len() > 1 {
                        miss_index_by_key.insert(key.clone(), miss_idx);
                    }
                    miss_keys.push(key);
                    miss_counts.push(1);
                    slot_to_miss.push((slot, miss_idx));
                }
            }
        }

        let cache_misses = miss_keys.len() as u64;
        companion_core::tuning::global_telemetry().record_embed_cache(cache_hits, cache_misses);

        if !miss_keys.is_empty() {
            let miss_refs: Vec<&str> = miss_keys.iter().map(String::as_str).collect();
            let computed = self.backend.embed(&miss_refs).await?;
            if computed.len() != miss_keys.len() {
                return Err(MemoryError::Embedding(format!(
                    "embedding backend '{}' returned {} vectors for {} inputs",
                    self.backend.name(),
                    computed.len(),
                    miss_keys.len()
                )));
            }

            let cache_cap = (companion_core::tuning::current_tuning()
                .memory
                .embedding_cache_capacity as usize)
                .max(EMBEDDING_CACHE_CAPACITY / 4);
            {
                let mut guard = self.cache.lock().map_err(|e| {
                    MemoryError::Embedding(format!("embedding cache poisoned: {e}"))
                })?;
                for (key, vec) in miss_keys.into_iter().zip(computed.iter()) {
                    guard.insert(key, vec.clone(), cache_cap);
                }
            }

            let mut computed_slots: Vec<Option<Vec<f32>>> =
                computed.into_iter().map(Some).collect();
            for (slot, miss_idx) in slot_to_miss {
                miss_counts[miss_idx] -= 1;
                let vec = if miss_counts[miss_idx] == 0 {
                    computed_slots[miss_idx].take().ok_or_else(|| {
                        MemoryError::Embedding(format!(
                            "missing computed embedding at miss index {miss_idx}"
                        ))
                    })?
                } else {
                    computed_slots[miss_idx]
                        .as_ref()
                        .ok_or_else(|| {
                            MemoryError::Embedding(format!(
                                "missing computed embedding at miss index {miss_idx}"
                            ))
                        })?
                        .clone()
                };
                results[slot] = Some(vec);
            }
        }

        results
            .into_iter()
            .enumerate()
            .map(|(i, opt)| {
                opt.ok_or_else(|| {
                    MemoryError::Embedding(format!("missing embedding result at index {i}"))
                })
            })
            .collect()
    }

    fn dimensions(&self) -> usize {
        self.backend.dimensions()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cosine(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
    }

    #[test]
    fn similar_phrases_score_higher_than_unrelated_phrases() {
        let emb = DeterministicLexicalEmbedder::default();
        let q = emb.embed_one("Rust async sqlite database");
        let related = emb.embed_one("SQLite async database in Rust");
        let unrelated = emb.embed_one("Chocolate croissant pastry recipe");
        assert!(cosine(&q, &related) > cosine(&q, &unrelated));
        assert!(cosine(&q, &related) > 0.6);

        // Empty / whitespace-only returns zero vector; Unicode tokens keep L2 norm == 1.
        assert!(emb.embed_one("   \t\n ").iter().all(|&x| x == 0.0));
        let uni = emb.embed_one("Café naïve αβγδ");
        let norm_sq: f32 = uni.iter().map(|x| x * x).sum();
        assert!((norm_sq - 1.0).abs() < 1e-5);
    }

    #[tokio::test]
    async fn hybrid_lexical_normalizes_and_bounds_cache_to_64() {
        let emb = HybridEmbedder::lexical_only();
        assert_eq!(emb.backend_name(), "lexical");
        assert_eq!(emb.dimensions(), 256);

        let v1 = emb.embed_one("  hello world  ").await.unwrap();
        let v2 = emb.embed_one("hello world").await.unwrap();
        assert_eq!(v1, v2);

        for i in 0..80 {
            let text = format!("entry number {i}");
            emb.embed_one(&text).await.unwrap();
        }
        let guard = emb.cache.lock().unwrap();
        assert_eq!(guard.entries.len(), 64);
        assert_eq!(guard.order.len(), 64);
    }

    #[tokio::test]
    async fn hybrid_batch_deduplicates_duplicate_misses_without_dropping_slots() {
        let emb = HybridEmbedder::lexical_only();
        let batch = emb.embed(&["  alpha  ", "beta", "alpha"]).await.unwrap();
        assert_eq!(batch.len(), 3);
        assert_eq!(batch[0], batch[2]);
        assert_ne!(batch[0], batch[1]);
    }
}
