//! Calibrated token estimation and exact Dreadnought token-counting integration.
//!
//! 1. Responsibility: Implements [`CalibratedTokenCounter`] with EMA ratio calibration, bounded exact-count caching, and `engram::TokenEstimator`.
//! 2. Why it exists: Replaces static 4-chars/token heuristics with runtime-calibrated estimates and exact counts from `/v1/responses/input_tokens`.
//! 3. Architectural boundaries: Context budgeting helper; uses `companion-engine` only for optional async exact counting.
//! 4. Dependencies: `companion-engine`, `jamjet-engram`, `std::sync`.
//! 5. Relationships: Exposed from `crates/context/src/lib.rs` and used by `ContextAssembler`.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};

use companion_engine::{ChatPromptMessage, DreadnoughtClient};

const DEFAULT_CPT_MILLI: u64 = 3_800;
const MIN_CPT: f64 = 1.5;
const MAX_CPT: f64 = 8.0;

#[derive(Debug, Default)]
struct BoundedTokenCache {
    map: HashMap<String, usize>,
    order: VecDeque<String>,
}

#[derive(Debug)]
struct CalibratedInner {
    chars_per_token_milli: AtomicU64,
    cache_len: AtomicUsize,
    cache: RwLock<BoundedTokenCache>,
}

/// Thread-safe, self-calibrating token estimator with a bounded exact-count cache.
#[derive(Debug, Clone)]
pub struct CalibratedTokenCounter {
    inner: Arc<CalibratedInner>,
}

impl Default for CalibratedTokenCounter {
    fn default() -> Self {
        Self::new()
    }
}

impl CalibratedTokenCounter {
    /// Creates a new counter initialized to `3.8` characters per token.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(CalibratedInner {
                chars_per_token_milli: AtomicU64::new(DEFAULT_CPT_MILLI),
                cache_len: AtomicUsize::new(0),
                cache: RwLock::new(BoundedTokenCache::default()),
            }),
        }
    }

    /// Returns the current calibrated characters-per-token ratio (clamped to `1.5..=8.0`).
    #[must_use]
    pub fn chars_per_token(&self) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let cpt = self.inner.chars_per_token_milli.load(Ordering::Acquire) as f64 / 1000.0;
        cpt.clamp(MIN_CPT, MAX_CPT)
    }

    /// Updates the characters-per-token estimate via an EMA (`alpha = 0.25`) from observed prompt usage.
    pub fn record_observed_ratio(&self, total_chars: usize, prompt_tokens: usize) {
        if total_chars == 0 || prompt_tokens == 0 {
            return;
        }
        let est = ((total_chars as f64) / self.chars_per_token()).ceil() as usize;
        companion_core::tuning::global_telemetry().record_token_est_error(est, prompt_tokens);
        let alpha = companion_core::tuning::current_tuning()
            .context
            .cpt_ema_alpha
            .clamp(0.05, 0.8);
        #[allow(clippy::cast_precision_loss)]
        let observed = (total_chars as f64 / prompt_tokens as f64).clamp(MIN_CPT, MAX_CPT);
        let _ = self.inner.chars_per_token_milli.try_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |old_milli| {
                #[allow(clippy::cast_precision_loss)]
                let old_cpt = (old_milli as f64 / 1000.0).clamp(MIN_CPT, MAX_CPT);
                let new_cpt = ((1.0 - alpha) * old_cpt + alpha * observed).clamp(MIN_CPT, MAX_CPT);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                Some((new_cpt * 1000.0).round() as u64)
            },
        );
    }

    /// Inserts an exact token count for `text` into the bounded exact-count cache.
    pub fn cache_exact(&self, text: &str, tokens: usize) {
        let ctx_cfg = companion_core::tuning::current_tuning().context.clone();
        let max_bytes = (ctx_cfg.token_cache_max_bytes as usize).clamp(512, 65_536);
        let cap = (ctx_cfg.token_cache_capacity as usize).clamp(32, 2048);
        if text.is_empty() || text.len() > max_bytes {
            return;
        }
        let Ok(mut guard) = self.inner.cache.write() else {
            return;
        };
        if let Some(existing) = guard.map.get_mut(text) {
            *existing = tokens;
            return;
        }
        while guard.map.len() >= cap {
            let Some(oldest) = guard.order.pop_front() else {
                break;
            };
            guard.map.remove(&oldest);
        }
        let key = text.to_owned();
        guard.order.push_back(key.clone());
        guard.map.insert(key, tokens);
        self.inner
            .cache_len
            .store(guard.map.len(), Ordering::Relaxed);
    }

    /// Queries Dreadnought `/v1/responses/input_tokens`, calibrates the EMA ratio, and returns exact tokens.
    pub async fn count_messages_exact(
        &self,
        client: &DreadnoughtClient,
        messages: &[ChatPromptMessage],
    ) -> Option<usize> {
        let exact_tokens = client.count_input_tokens(messages).await.ok()?;
        let chars: usize = messages.iter().map(|m| m.content.len()).sum();
        if exact_tokens > 0 && chars > 0 {
            self.record_observed_ratio(chars, exact_tokens);
        }
        if messages.len() == 1 {
            self.cache_exact(&messages[0].content, exact_tokens);
        }
        Some(exact_tokens)
    }
}

impl engram::TokenEstimator for CalibratedTokenCounter {
    fn estimate(&self, text: &str) -> usize {
        if text.is_empty() {
            return 0;
        }
        if self.inner.cache_len.load(Ordering::Relaxed) > 0
            && let Ok(guard) = self.inner.cache.read()
            && let Some(&tokens) = guard.map.get(text)
        {
            return tokens;
        }
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        {
            ((text.len() as f64 / self.chars_per_token()).ceil() as usize).max(1)
        }
    }
}
