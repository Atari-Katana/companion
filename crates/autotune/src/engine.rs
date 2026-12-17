//! Closed-loop autotuner state machine with pressure selection, bounded steps, and rollback.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use companion_core::tuning::{
    TelemetrySnapshot, TunableBounds, TunableDescriptor, TunableValue, TuningConfig,
    all_descriptors, current_tuning, global_telemetry, install_tuning,
};
use serde::{Deserialize, Serialize};

use crate::microbench::{MicrobenchMetrics, run_local_microbenchmarks};
use crate::objective::{AutotuneObjectiveScore, score_objective};

const MAX_HISTORY_ENTRIES: usize = 64;

/// Structured report emitted after each 5-heartbeat autotuner cycle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutotuneCycleReport {
    /// Monotonic autotuner cycle number.
    pub cycle: u64,
    /// Heartbeat tick sequence that triggered this cycle.
    pub tick_seq: u64,
    /// Timestamp when evaluation finished.
    pub timestamp: DateTime<Utc>,
    /// Measured throughput sub-score in `[0.0, 1.0]`.
    pub throughput_score: f64,
    /// Measured accuracy sub-score in `[0.0, 1.0]`.
    pub accuracy_score: f64,
    /// Measured composite objective score in `[0.0, 1.0]`.
    pub composite_score: f64,
    /// Key evaluated/rolled back from the prior cycle (if any), else baseline.
    pub evaluated_key: Option<String>,
    /// Whether the prior cycle's trial passed without regression (`true`) or rolled back (`false`).
    pub accepted: bool,
    /// Whether this cycle achieved a new best composite score.
    pub improved: bool,
    /// Next candidate autotune point installed for the upcoming 5-heartbeat window.
    pub next_trial_key: Option<String>,
    /// Concise rationale for why this cycle adjusted or rolled back a point.
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrialKind {
    Microbench,
    Pressure,
    Exploratory,
}

#[derive(Debug, Clone)]
struct PendingTrial {
    key: &'static str,
    previous_value: TunableValue,
    baseline_score: f64,
    direction: i8,
    kind: TrialKind,
}

#[derive(Debug)]
struct AutotunerState {
    cycles: u64,
    rollbacks: u64,
    last_activity: u64,
    round_robin_idx: usize,
    directions: HashMap<&'static str, i8>,
    best_score: f64,
    best_config: TuningConfig,
    pending: Option<PendingTrial>,
    last_micro: Option<MicrobenchMetrics>,
    history: VecDeque<AutotuneCycleReport>,
}

impl Default for AutotunerState {
    fn default() -> Self {
        Self {
            cycles: 0,
            rollbacks: 0,
            last_activity: 0,
            round_robin_idx: 0,
            directions: HashMap::new(),
            best_score: 0.0,
            best_config: TuningConfig::default(),
            pending: None,
            last_micro: None,
            history: VecDeque::with_capacity(MAX_HISTORY_ENTRIES),
        }
    }
}

/// Thread-safe closed-loop optimizer adapting all 108 Companion autotune points.
#[derive(Debug, Default)]
pub struct CompanionAutotuner {
    inner: Arc<Mutex<AutotunerState>>,
}

impl CompanionAutotuner {
    /// Creates a new [`CompanionAutotuner`] initialized from `current_tuning()`.
    #[must_use]
    pub fn new() -> Self {
        let st = AutotunerState {
            best_config: (*current_tuning()).clone(),
            ..AutotunerState::default()
        };
        Self {
            inner: Arc::new(Mutex::new(st)),
        }
    }

    /// Runs one closed-loop autotune evaluation & proposal cycle using process telemetry.
    pub fn run_cycle(&self, tick_seq: u64) -> AutotuneCycleReport {
        let snap = global_telemetry().snapshot();
        self.evaluate_cycle_with_snapshot(tick_seq, &snap)
    }

    /// Deterministic cycle entry point accepting an explicit [`TelemetrySnapshot`].
    pub fn evaluate_cycle_with_snapshot(
        &self,
        tick_seq: u64,
        snap: &TelemetrySnapshot,
    ) -> AutotuneCycleReport {
        let mut guard = match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };

        let mut cfg = (*current_tuning()).clone();
        let micro = if cfg.autotune.microbench_enabled {
            let should_probe = guard.cycles == 0
                || guard.last_micro.is_none()
                || guard.cycles.is_multiple_of(12)
                || guard
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.kind == TrialKind::Microbench);
            if should_probe {
                let measured = run_local_microbenchmarks(cfg.memory.bge_max_threads as usize);
                guard.last_micro = Some(measured);
            }
            guard.last_micro
        } else {
            guard.last_micro = None;
            None
        };

        let score = score_objective(snap, micro.as_ref(), &cfg);
        let act = snap.activity_count();
        let new_activity = act > guard.last_activity;
        let mut accepted = true;
        let mut improved = false;
        let mut evaluated_key = None;
        let mut reason = if new_activity {
            String::from("baseline evaluation")
        } else {
            String::from("idle heartbeat: holding stable profile")
        };

        if let Some(trial) = guard.pending.take() {
            let base = trial.baseline_score.max(1e-6);
            let rel_pct = ((score.composite - trial.baseline_score) / base) * 100.0;
            let severe_drop = rel_pct < -cfg.autotune.rollback_regression_pct;
            if trial.kind != TrialKind::Microbench && !new_activity && !severe_drop {
                guard.pending = Some(trial);
                reason = "idle heartbeat: awaiting workload activity to score trial".to_owned();
            } else {
                evaluated_key = Some(trial.key.to_owned());
                let exploratory_no_gain = trial.kind == TrialKind::Exploratory
                    && rel_pct <= cfg.autotune.min_improvement_pct;
                if severe_drop || exploratory_no_gain {
                    accepted = false;
                    guard.rollbacks = guard.rollbacks.saturating_add(1);
                    let _ = cfg.set_value(trial.key, trial.previous_value);
                    guard.directions.insert(trial.key, -trial.direction);
                    install_tuning(cfg.clone());
                    reason = format!("rolled back `{}` ({rel_pct:+.2}% delta)", trial.key);
                } else {
                    guard.directions.insert(trial.key, trial.direction);
                    if score.composite
                        >= guard.best_score * (1.0 + cfg.autotune.min_improvement_pct / 100.0)
                        || guard.cycles == 0
                    {
                        guard.best_score = score.composite;
                        guard.best_config = cfg.clone();
                        improved = true;
                    }
                    reason = format!("accepted `{}` ({rel_pct:+.2}% delta)", trial.key);
                }
            }
        } else if score.composite > guard.best_score {
            guard.best_score = score.composite;
            guard.best_config = cfg.clone();
            improved = true;
        }

        let mut next_trial_key = None;
        if cfg.autotune.enabled && guard.pending.is_none() {
            let (desc, target_override, trial_kind, pick_reason) = select_candidate_point(
                snap,
                micro.as_ref(),
                &cfg,
                new_activity,
                &mut guard.round_robin_idx,
            );
            if let Some(d) = desc
                && let Some(prev_val) = cfg.get_value(d.key)
            {
                let dir = *guard.directions.get(d.key).unwrap_or(&1);
                let candidate_val = target_override.unwrap_or_else(|| {
                    step_value(d, prev_val, dir, cfg.autotune.exploration_step_scale)
                });
                if candidate_val != prev_val && cfg.set_value(d.key, candidate_val).is_ok() {
                    install_tuning(cfg);
                    guard.pending = Some(PendingTrial {
                        key: d.key,
                        previous_value: prev_val,
                        baseline_score: score.composite,
                        direction: dir,
                        kind: trial_kind,
                    });
                    next_trial_key = Some(d.key.to_owned());
                    if evaluated_key.is_none() {
                        reason = pick_reason;
                    }
                }
            }
        } else if !cfg.autotune.enabled {
            reason = "autotune disabled; monitoring only".to_owned();
        }

        guard.last_activity = act;
        guard.cycles = guard.cycles.saturating_add(1);
        let report = AutotuneCycleReport {
            cycle: guard.cycles,
            tick_seq,
            timestamp: Utc::now(),
            throughput_score: score.throughput,
            accuracy_score: score.accuracy,
            composite_score: score.composite,
            evaluated_key,
            accepted,
            improved,
            next_trial_key,
            reason,
        };
        if guard.history.len() >= MAX_HISTORY_ENTRIES {
            guard.history.pop_front();
        }
        guard.history.push_back(report.clone());
        report
    }

    /// Returns the most recent completed cycle report, if any.
    #[must_use]
    pub fn latest_report(&self) -> Option<AutotuneCycleReport> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.history.back().cloned())
    }

    /// Returns a snapshot of bounded cycle history (up to 64 entries).
    #[must_use]
    pub fn history(&self) -> Vec<AutotuneCycleReport> {
        self.inner
            .lock()
            .map(|g| g.history.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Returns total completed autotuner cycles.
    #[must_use]
    pub fn cycle_count(&self) -> u64 {
        self.inner.lock().map(|g| g.cycles).unwrap_or(0)
    }

    /// Returns total automatic regression rollbacks executed.
    #[must_use]
    pub fn rollback_count(&self) -> u64 {
        self.inner.lock().map(|g| g.rollbacks).unwrap_or(0)
    }

    /// Returns the best observed composite objective score.
    #[must_use]
    pub fn best_score(&self) -> f64 {
        self.inner.lock().map(|g| g.best_score).unwrap_or(0.0)
    }

    /// Returns the latest score snapshot recomputed directly from current telemetry & tuning.
    #[must_use]
    pub fn current_objective(&self) -> AutotuneObjectiveScore {
        let cfg = current_tuning();
        let snap = global_telemetry().snapshot();
        score_objective(&snap, None, &cfg)
    }
}

fn find_live(key: &str) -> Option<&'static TunableDescriptor> {
    all_descriptors()
        .iter()
        .find(|d| d.key == key && d.live_mutable)
}

fn is_safe_for_blind_exploration(key: &str) -> bool {
    if key.starts_with("autotune.") {
        return false;
    }
    !matches!(
        key,
        "engine.chat_temperature"
            | "engine.chat_top_p"
            | "engine.chat_presence_penalty"
            | "engine.chat_frequency_penalty"
            | "engine.chat_max_completion_tokens"
            | "context.default_max_tokens"
            | "context.completion_reserve_tokens"
            | "pipeline.post_turn_classify_enabled"
            | "pipeline.post_turn_extract_enabled"
            | "pipeline.preempt_background_on_send"
            | "emotion.appraisal_enabled"
            | "agents.require_write_confirmation"
            | "storage.persist_autotune_profile"
    )
}

fn select_candidate_point(
    snap: &TelemetrySnapshot,
    micro: Option<&MicrobenchMetrics>,
    cfg: &TuningConfig,
    new_activity: bool,
    rr_idx: &mut usize,
) -> (
    Option<&'static TunableDescriptor>,
    Option<TunableValue>,
    TrialKind,
    String,
) {
    if let Some(m) = micro
        && m.best_bge_threads != cfg.memory.bge_max_threads as usize
        && let Some(d) = find_live("memory.bge_max_threads")
    {
        return (
            Some(d),
            Some(TunableValue::Uint(m.best_bge_threads as u64)),
            TrialKind::Microbench,
            format!("microbench recommends {} BGE threads", m.best_bge_threads),
        );
    }

    if !new_activity {
        return (
            None,
            None,
            TrialKind::Pressure,
            "idle heartbeat: no new workload activity".to_owned(),
        );
    }

    if snap.ema_ttft_ms > 240.0
        && !cfg.pipeline.classify_only_when_uncertain
        && let Some(d) = find_live("pipeline.classify_only_when_uncertain")
    {
        return (
            Some(d),
            Some(TunableValue::Bool(true)),
            TrialKind::Pressure,
            "high TTFT pressure: gating post-turn classification on uncertainty".to_owned(),
        );
    }

    let trunc_total = snap.context_clean_packs + snap.context_truncated_packs;
    if trunc_total >= 4
        && snap.context_truncated_packs * 4 > trunc_total
        && cfg.context.completion_reserve_tokens > 256
        && let Some(d) = find_live("context.completion_reserve_tokens")
    {
        let next = (cfg.context.completion_reserve_tokens - 128).max(256);
        return (
            Some(d),
            Some(TunableValue::Uint(next)),
            TrialKind::Pressure,
            "high prompt truncation pressure: lowering completion reserve".to_owned(),
        );
    }

    let cache_total = snap.embed_cache_hits + snap.embed_cache_misses;
    if cache_total >= 8
        && snap.embed_cache_hits * 2 < cache_total
        && cfg.memory.embedding_cache_capacity < 512
        && let Some(d) = find_live("memory.embedding_cache_capacity")
    {
        let next = (cfg.memory.embedding_cache_capacity * 2).min(512);
        return (
            Some(d),
            Some(TunableValue::Uint(next)),
            TrialKind::Pressure,
            "low embed cache hit rate: expanding cache capacity".to_owned(),
        );
    }

    let cls_total = snap.classifier_json_ok + snap.classifier_json_fail;
    if cls_total >= 3
        && snap.classifier_json_fail * 5 > cls_total
        && cfg.context.classifier_llm_max_tokens < 128
        && let Some(d) = find_live("context.classifier_llm_max_tokens")
    {
        let next = (cfg.context.classifier_llm_max_tokens + 16).min(128);
        return (
            Some(d),
            Some(TunableValue::Uint(next)),
            TrialKind::Pressure,
            "classifier JSON parse failures: expanding classifier token cap".to_owned(),
        );
    }

    let app_total = snap.appraisal_json_ok + snap.appraisal_json_fail;
    if app_total >= 3
        && snap.appraisal_json_fail * 5 > app_total
        && cfg.emotion.appraisal_max_tokens < 128
        && let Some(d) = find_live("emotion.appraisal_max_tokens")
    {
        let next = (cfg.emotion.appraisal_max_tokens + 16).min(128);
        return (
            Some(d),
            Some(TunableValue::Uint(next)),
            TrialKind::Pressure,
            "appraisal JSON parse failures: expanding appraisal token cap".to_owned(),
        );
    }

    let live: Vec<&'static TunableDescriptor> = all_descriptors()
        .iter()
        .filter(|d| d.live_mutable && is_safe_for_blind_exploration(d.key))
        .collect();
    if live.is_empty() {
        return (
            None,
            None,
            TrialKind::Exploratory,
            "no live-mutable descriptors available".to_owned(),
        );
    }
    let idx = *rr_idx % live.len();
    *rr_idx = rr_idx.wrapping_add(1);
    let chosen = live[idx];
    (
        Some(chosen),
        None,
        TrialKind::Exploratory,
        format!("coordinate exploration on `{}`", chosen.key),
    )
}

fn step_value(d: &TunableDescriptor, curr: TunableValue, dir: i8, scale: f64) -> TunableValue {
    let sign = if dir >= 0 { 1.0_f64 } else { -1.0_f64 };
    match (d.bounds, curr) {
        (TunableBounds::UintRange { min, max }, TunableValue::Uint(v)) => {
            let span = max.saturating_sub(min);
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss
            )]
            let delta = ((span as f64) * scale.clamp(0.02, 0.5)).round().max(1.0) as u64;
            let next = if dir >= 0 {
                let inc = v.saturating_add(delta);
                if inc > max {
                    v.saturating_sub(delta).max(min)
                } else {
                    inc
                }
            } else if v >= min + delta {
                v - delta
            } else {
                v.saturating_add(delta).min(max)
            };
            TunableValue::Uint(next.clamp(min, max))
        }
        (TunableBounds::FloatRange { min, max }, TunableValue::Float(v)) => {
            let span = (max - min).abs();
            let delta = (span * scale.clamp(0.02, 0.5)).max(0.01);
            let raw = v + sign * delta;
            let next = if raw > max || raw < min {
                (v - sign * delta).clamp(min, max)
            } else {
                raw.clamp(min, max)
            };
            let rounded = (next * 1000.0).round() / 1000.0;
            TunableValue::Float(rounded.clamp(min, max))
        }
        (TunableBounds::Bool, TunableValue::Bool(b)) => TunableValue::Bool(!b),
        (_, other) => other,
    }
}
