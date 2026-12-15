//! Throughput and accuracy objective scoring from live Companion telemetry.

use companion_core::tuning::{TelemetrySnapshot, TuningConfig};

use crate::microbench::MicrobenchMetrics;

/// Normalized optimization scores in `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutotuneObjectiveScore {
    /// Combined throughput sub-score (decode TPS, TTFT, recall/embed/SQLite latency, cache hits, scheduler health).
    pub throughput: f64,
    /// Combined accuracy sub-score (context retention, token estimator fit, recall hit rate, JSON schema validity, verification & completion reliability).
    pub accuracy: f64,
    /// Weighted composite score governed by `autotune.throughput_weight` and `autotune.accuracy_weight`.
    pub composite: f64,
}

fn ratio_or_default(good: u64, bad: u64, default_val: f64) -> f64 {
    let total = good.saturating_add(bad);
    if total == 0 {
        default_val
    } else {
        #[allow(clippy::cast_precision_loss)]
        {
            (good as f64 / total as f64).clamp(0.0, 1.0)
        }
    }
}

/// Evaluates normalized throughput, accuracy, and composite objective scores from telemetry and microbenchmarks.
#[must_use]
pub fn score_objective(
    snap: &TelemetrySnapshot,
    micro: Option<&MicrobenchMetrics>,
    cfg: &TuningConfig,
) -> AutotuneObjectiveScore {
    let tps_norm = (snap.ema_decode_tok_s / 80.0).clamp(0.0, 1.0);
    let ttft_norm = (1.0 / (1.0 + (snap.ema_ttft_ms.max(1.0) / 300.0))).clamp(0.0, 1.0);
    let recall_speed = (1.0 / (1.0 + (snap.ema_recall_ms.max(0.1) / 10.0))).clamp(0.0, 1.0);
    let embed_speed = (1.0 / (1.0 + (snap.ema_embed_ms.max(0.1) / 50.0))).clamp(0.0, 1.0);
    let sqlite_speed = (1.0 / (1.0 + (snap.ema_sqlite_ms.max(0.1) / 10.0))).clamp(0.0, 1.0);
    let cache_hit = ratio_or_default(snap.embed_cache_hits, snap.embed_cache_misses, 0.75);
    let micro_speed = micro.map_or(embed_speed, |m| {
        (1.0 / (1.0 + (m.best_matmul_us.max(10.0) / 2500.0))).clamp(0.0, 1.0)
    });
    let hb_penalty = {
        #[allow(clippy::cast_precision_loss)]
        let p = (snap.heartbeat_overlaps + snap.heartbeat_timeouts * 2) as f64 * 0.02;
        p.clamp(0.0, 0.35)
    };

    let throughput = (0.30 * tps_norm
        + 0.25 * ttft_norm
        + 0.12 * recall_speed
        + 0.10 * embed_speed
        + 0.10 * cache_hit
        + 0.08 * micro_speed
        + 0.05 * sqlite_speed
        - hb_penalty)
        .clamp(0.0, 1.0);

    let context_retention =
        ratio_or_default(snap.context_clean_packs, snap.context_truncated_packs, 0.90);
    let estimator_fit = (1.0 - snap.ema_token_est_rel_err.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let recall_hit = if snap.recall_attempts == 0 {
        0.85
    } else {
        #[allow(clippy::cast_precision_loss)]
        {
            (snap.recall_hits as f64 / snap.recall_attempts as f64).clamp(0.0, 1.0)
        }
    };
    let classifier_acc = ratio_or_default(snap.classifier_json_ok, snap.classifier_json_fail, 0.90);
    let appraisal_acc = ratio_or_default(snap.appraisal_json_ok, snap.appraisal_json_fail, 0.90);
    let extract_acc = ratio_or_default(snap.extract_ok, snap.extract_fail, 0.90);
    let turn_reliability = ratio_or_default(snap.turns_completed, snap.turns_failed, 0.98);
    let coherence_acc = if snap.total_scored_responses == 0 {
        1.0
    } else {
        #[allow(clippy::cast_precision_loss)]
        {
            (1.0 - (snap.degenerated_responses as f64 / snap.total_scored_responses as f64) * 2.0)
                .clamp(0.0, 1.0)
        }
    };
    let verify_penalty = if snap.verify_runs == 0 {
        0.0
    } else {
        #[allow(clippy::cast_precision_loss)]
        {
            ((snap.verify_discrepancies as f64 / snap.verify_runs as f64) * 0.05).clamp(0.0, 0.25)
        }
    };

    let accuracy = (0.15 * context_retention
        + 0.12 * estimator_fit
        + 0.13 * recall_hit
        + 0.12 * classifier_acc
        + 0.12 * appraisal_acc
        + 0.08 * extract_acc
        + 0.08 * turn_reliability
        + 0.20 * coherence_acc
        - verify_penalty)
        .clamp(0.0, 1.0);

    let w_t = cfg.autotune.throughput_weight.max(0.01);
    let w_a = cfg.autotune.accuracy_weight.max(0.01);
    let composite = ((w_t * throughput + w_a * accuracy) / (w_t + w_a)).clamp(0.0, 1.0);

    AutotuneObjectiveScore {
        throughput,
        accuracy,
        composite,
    }
}
