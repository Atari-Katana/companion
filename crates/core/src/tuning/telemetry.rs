//! Thread-safe runtime telemetry accumulator for live autotuning feedback.

use std::sync::Mutex;

const EMA_ALPHA: f64 = 0.25;

fn update_ema(current: &mut f64, samples: &mut u64, sample: f64) {
    if !sample.is_finite() {
        return;
    }
    if *samples == 0 {
        *current = sample;
    } else {
        *current = (1.0 - EMA_ALPHA) * (*current) + EMA_ALPHA * sample;
    }
    *samples = samples.saturating_add(1);
}

/// Aggregated throughput and accuracy observations across Companion subsystems.
#[derive(Debug, Clone, PartialEq)]
pub struct TelemetrySnapshot {
    /// Completed foreground streaming turns.
    pub turns_completed: u64,
    /// Failed or error-terminated turns.
    pub turns_failed: u64,
    /// Cancelled turns.
    pub turns_cancelled: u64,
    /// EMA time-to-first-token in milliseconds.
    pub ema_ttft_ms: f64,
    /// EMA decode throughput in tokens/sec.
    pub ema_decode_tok_s: f64,
    /// EMA inter-token latency in milliseconds.
    pub ema_itl_ms: f64,
    /// EMA Engram recall latency in milliseconds.
    pub ema_recall_ms: f64,
    /// Recall calls returning at least one fact.
    pub recall_hits: u64,
    /// Total non-empty store recall attempts.
    pub recall_attempts: u64,
    /// EMA embedding forward-pass latency in milliseconds.
    pub ema_embed_ms: f64,
    /// Embedding cache hits.
    pub embed_cache_hits: u64,
    /// Embedding cache misses.
    pub embed_cache_misses: u64,
    /// Number of assembled prompts that retained at least one prior turn or had empty history.
    pub context_clean_packs: u64,
    /// Number of assembled prompts that dropped older history turns to fit budget.
    pub context_truncated_packs: u64,
    /// Relative estimation error samples accumulated from observed vs predicted prompt tokens.
    pub ema_token_est_rel_err: f64,
    /// Number of token calibration samples recorded.
    pub token_est_samples: u64,
    /// Post-turn classifier calls returning valid structured JSON.
    pub classifier_json_ok: u64,
    /// Post-turn classifier calls falling back on invalid/non-JSON output.
    pub classifier_json_fail: u64,
    /// Post-turn LLM emotion appraisal calls returning valid JSON.
    pub appraisal_json_ok: u64,
    /// Post-turn LLM emotion appraisal failures or non-JSON responses.
    pub appraisal_json_fail: u64,
    /// Post-turn Engram extractions succeeding.
    pub extract_ok: u64,
    /// Post-turn Engram extractions failing.
    pub extract_fail: u64,
    /// CoV verifications completing without error.
    pub verify_runs: u64,
    /// Total discrepancies flagged by CoV verification.
    pub verify_discrepancies: u64,
    /// EMA SQLite operation latency in milliseconds.
    pub ema_sqlite_ms: f64,
    /// Heartbeat subscriber overlap skips observed.
    pub heartbeat_overlaps: u64,
    /// Heartbeat subscriber timeouts observed.
    pub heartbeat_timeouts: u64,
    /// Assistant turns flagged for token degeneration, UTF-8 corruption, or n-gram loops.
    pub degenerated_responses: u64,
    /// Total assistant responses scored for linguistic coherence.
    pub total_scored_responses: u64,
    #[doc(hidden)]
    ttft_samples: u64,
    #[doc(hidden)]
    tps_samples: u64,
    #[doc(hidden)]
    itl_samples: u64,
    #[doc(hidden)]
    recall_lat_samples: u64,
    #[doc(hidden)]
    embed_samples: u64,
    #[doc(hidden)]
    sqlite_samples: u64,
}

impl Default for TelemetrySnapshot {
    fn default() -> Self {
        Self {
            turns_completed: 0,
            turns_failed: 0,
            turns_cancelled: 0,
            ema_ttft_ms: 140.0,
            ema_decode_tok_s: 55.0,
            ema_itl_ms: 18.0,
            ema_recall_ms: 2.0,
            recall_hits: 0,
            recall_attempts: 0,
            ema_embed_ms: 20.0,
            embed_cache_hits: 0,
            embed_cache_misses: 0,
            context_clean_packs: 0,
            context_truncated_packs: 0,
            ema_token_est_rel_err: 0.05,
            token_est_samples: 0,
            classifier_json_ok: 0,
            classifier_json_fail: 0,
            appraisal_json_ok: 0,
            appraisal_json_fail: 0,
            extract_ok: 0,
            extract_fail: 0,
            verify_runs: 0,
            verify_discrepancies: 0,
            ema_sqlite_ms: 1.5,
            heartbeat_overlaps: 0,
            heartbeat_timeouts: 0,
            degenerated_responses: 0,
            total_scored_responses: 0,
            ttft_samples: 0,
            tps_samples: 0,
            itl_samples: 0,
            recall_lat_samples: 0,
            embed_samples: 0,
            sqlite_samples: 0,
        }
    }
}

impl TelemetrySnapshot {
    /// Total active workload events (turns, recalls, context packs, background LLM calls, verifications).
    #[must_use]
    pub const fn activity_count(&self) -> u64 {
        self.turns_completed
            + self.turns_failed
            + self.recall_attempts
            + self.context_clean_packs
            + self.context_truncated_packs
            + self.classifier_json_ok
            + self.classifier_json_fail
            + self.appraisal_json_ok
            + self.appraisal_json_fail
            + self.verify_runs
    }
}

/// Process-wide thread-safe telemetry accumulator backing `companion-autotune`.
#[derive(Debug, Default)]
pub struct TuningTelemetry {
    inner: Mutex<TelemetrySnapshot>,
}

impl TuningTelemetry {
    fn with_lock(&self, f: impl FnOnce(&mut TelemetrySnapshot)) {
        match self.inner.lock() {
            Ok(mut guard) => f(&mut guard),
            Err(mut poisoned) => f(poisoned.get_mut()),
        }
    }

    /// Returns a cloned snapshot of all telemetry metrics.
    #[must_use]
    pub fn snapshot(&self) -> TelemetrySnapshot {
        match self.inner.lock() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Resets accumulated counters and EMAs back to baseline defaults.
    pub fn reset(&self) {
        self.with_lock(|s| *s = TelemetrySnapshot::default());
    }

    /// Records foreground streaming turn completion metrics.
    pub fn record_turn(
        &self,
        succeeded: bool,
        cancelled: bool,
        ttft_ms: Option<f64>,
        decode_tok_s: Option<f64>,
        itl_ms: Option<f64>,
    ) {
        self.with_lock(|s| {
            if cancelled {
                s.turns_cancelled = s.turns_cancelled.saturating_add(1);
            } else if succeeded {
                s.turns_completed = s.turns_completed.saturating_add(1);
            } else {
                s.turns_failed = s.turns_failed.saturating_add(1);
            }
            if let Some(ttft) = ttft_ms {
                let mut n = s.ttft_samples;
                update_ema(&mut s.ema_ttft_ms, &mut n, ttft);
                s.ttft_samples = n;
            }
            if let Some(tps) = decode_tok_s {
                let mut n = s.tps_samples;
                update_ema(&mut s.ema_decode_tok_s, &mut n, tps);
                s.tps_samples = n;
            }
            if let Some(itl) = itl_ms {
                let mut n = s.itl_samples;
                update_ema(&mut s.ema_itl_ms, &mut n, itl);
                s.itl_samples = n;
            }
        });
    }

    /// Records prompt assembly retention vs history truncation.
    pub fn record_context(&self, history_total: usize, history_retained: usize) {
        self.with_lock(|s| {
            if history_retained >= history_total {
                s.context_clean_packs = s.context_clean_packs.saturating_add(1);
            } else {
                s.context_truncated_packs = s.context_truncated_packs.saturating_add(1);
            }
        });
    }

    /// Records relative prompt token estimation error in `[0.0, 1.0]`.
    pub fn record_token_est_error(&self, estimated_tokens: usize, observed_tokens: usize) {
        if observed_tokens == 0 {
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        let rel = (estimated_tokens as f64 - observed_tokens as f64).abs() / observed_tokens as f64;
        self.with_lock(|s| {
            let mut n = s.token_est_samples;
            update_ema(&mut s.ema_token_est_rel_err, &mut n, rel.min(1.0));
            s.token_est_samples = n;
        });
    }

    /// Records Engram recall timing and non-empty result count.
    pub fn record_recall(&self, latency_ms: f64, non_empty_store: bool, hits: usize) {
        self.with_lock(|s| {
            let mut n = s.recall_lat_samples;
            update_ema(&mut s.ema_recall_ms, &mut n, latency_ms);
            s.recall_lat_samples = n;
            if non_empty_store {
                s.recall_attempts = s.recall_attempts.saturating_add(1);
                if hits > 0 {
                    s.recall_hits = s.recall_hits.saturating_add(1);
                }
            }
        });
    }

    /// Records dense neural embedding compute latency.
    pub fn record_embed(&self, latency_ms: f64) {
        self.with_lock(|s| {
            let mut n = s.embed_samples;
            update_ema(&mut s.ema_embed_ms, &mut n, latency_ms);
            s.embed_samples = n;
        });
    }

    /// Records `HybridEmbedder` cache hits and misses.
    pub fn record_embed_cache(&self, hits: u64, misses: u64) {
        self.with_lock(|s| {
            s.embed_cache_hits = s.embed_cache_hits.saturating_add(hits);
            s.embed_cache_misses = s.embed_cache_misses.saturating_add(misses);
        });
    }

    /// Records whether post-turn LLM classification produced valid JSON.
    pub fn record_classifier(&self, json_valid: bool) {
        self.with_lock(|s| {
            if json_valid {
                s.classifier_json_ok = s.classifier_json_ok.saturating_add(1);
            } else {
                s.classifier_json_fail = s.classifier_json_fail.saturating_add(1);
            }
        });
    }

    /// Records whether post-turn LLM emotion appraisal produced valid JSON.
    pub fn record_emotion_appraisal(&self, json_valid: bool) {
        self.with_lock(|s| {
            if json_valid {
                s.appraisal_json_ok = s.appraisal_json_ok.saturating_add(1);
            } else {
                s.appraisal_json_fail = s.appraisal_json_fail.saturating_add(1);
            }
        });
    }

    /// Records post-turn Engram fact extraction success vs failure.
    pub fn record_extract(&self, ok: bool) {
        self.with_lock(|s| {
            if ok {
                s.extract_ok = s.extract_ok.saturating_add(1);
            } else {
                s.extract_fail = s.extract_fail.saturating_add(1);
            }
        });
    }

    /// Records CoV verification run outcomes and discrepancy counts.
    pub fn record_verify(&self, discrepancies: usize) {
        self.with_lock(|s| {
            s.verify_runs = s.verify_runs.saturating_add(1);
            s.verify_discrepancies = s
                .verify_discrepancies
                .saturating_add(u64::try_from(discrepancies).unwrap_or(u64::MAX));
        });
    }

    /// Records SQLite operation latency in milliseconds.
    pub fn record_sqlite(&self, latency_ms: f64) {
        self.with_lock(|s| {
            let mut n = s.sqlite_samples;
            update_ema(&mut s.ema_sqlite_ms, &mut n, latency_ms);
            s.sqlite_samples = n;
        });
    }

    /// Synchronizes cumulative heartbeat overlap & timeout counters from scheduler diagnostics.
    pub fn record_heartbeat(&self, overlaps: u64, timeouts: u64) {
        self.with_lock(|s| {
            s.heartbeat_overlaps = overlaps;
            s.heartbeat_timeouts = timeouts;
        });
    }

    /// Records whether a completed assistant reply exhibited degeneration (repetition loop or UTF-8 corruption).
    pub fn record_response_quality(&self, degenerated: bool) {
        self.with_lock(|s| {
            s.total_scored_responses = s.total_scored_responses.saturating_add(1);
            if degenerated {
                s.degenerated_responses = s.degenerated_responses.saturating_add(1);
            }
        });
    }
}
