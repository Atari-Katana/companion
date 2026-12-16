//! Additional tuning domain structs (`Agents`, `Pipeline`, `Storage`, `Operations`, `Autotune`).

use serde::{Deserialize, Serialize};

/// Rig agent orchestration parameters (10 points).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentsTuning {
    /// Max multi-step tool loop iterations per turn.
    pub max_tool_depth: u64,
    /// Wall-clock timeout budget for agent turns in seconds.
    pub max_duration_secs: u64,
    /// Sampling temperature used by Rig agent runs.
    pub temperature: f64,
    /// Bounded MPSC channel capacity for live tool status cards.
    pub tool_updates_channel_cap: u64,
    /// Max prior turns converted into Rig history.
    pub history_window_turns: u64,
    /// Max retries on transient tool failure.
    pub tool_retry_limit: u64,
    /// Max character length retained from any single tool output.
    pub tool_result_max_chars: u64,
    /// Whether independent tool calls may execute in parallel.
    pub parallel_tool_dispatch: bool,
    /// Whether mutating tools require explicit user confirmation.
    pub require_write_confirmation: bool,
    /// Budgeted preamble tokens reserved for agent instructions.
    pub preamble_max_tokens: u64,
}

impl Default for AgentsTuning {
    fn default() -> Self {
        Self {
            max_tool_depth: 6,
            max_duration_secs: 120,
            temperature: 0.2,
            tool_updates_channel_cap: 64,
            history_window_turns: 12,
            tool_retry_limit: 1,
            tool_result_max_chars: 4096,
            parallel_tool_dispatch: false,
            require_write_confirmation: false,
            preamble_max_tokens: 512,
        }
    }
}

/// Post-turn async scheduling and runtime channel parameters (10 points).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PipelineTuning {
    /// Cancellable idle quiet window before starting post-turn Dreadnought calls.
    pub post_turn_settle_ms: u64,
    /// Whether post-turn LLM persistence classification runs.
    pub post_turn_classify_enabled: bool,
    /// Whether post-turn Engram fact extraction runs.
    pub post_turn_extract_enabled: bool,
    /// Skip LLM classification unless deterministic Tier-1 flagged uncertainty.
    pub classify_only_when_uncertain: bool,
    /// Max prefix characters used when auto-renaming new conversations.
    pub auto_rename_max_chars: u64,
    /// UiCommand channel capacity.
    pub cmd_channel_capacity: u64,
    /// UiEvent channel capacity.
    pub event_channel_capacity: u64,
    /// Domain EventBus broadcast buffer capacity.
    pub event_bus_capacity: u64,
    /// Multi-threaded Tokio worker count at startup.
    pub tokio_worker_threads: u64,
    /// Preempt active post-turn background tasks when a new user turn dispatches.
    pub preempt_background_on_send: bool,
}

impl Default for PipelineTuning {
    fn default() -> Self {
        Self {
            post_turn_settle_ms: 200,
            post_turn_classify_enabled: true,
            post_turn_extract_enabled: true,
            classify_only_when_uncertain: false,
            auto_rename_max_chars: 36,
            cmd_channel_capacity: 128,
            event_channel_capacity: 512,
            event_bus_capacity: 256,
            tokio_worker_threads: 4,
            preempt_background_on_send: true,
        }
    }
}

/// SQLite storage and persistence parameters (8 points).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageTuning {
    /// SQLite `busy_timeout` pragma in milliseconds.
    pub busy_timeout_ms: u64,
    /// Maximum SQLite pool connections.
    pub max_connections: u64,
    /// Background app_state flush interval in seconds.
    pub state_flush_cadence_secs: u64,
    /// WAL autocheckpoint page threshold.
    pub wal_autocheckpoint_pages: u64,
    /// SQLite page cache size in KiB.
    pub cache_size_kib: u64,
    /// Default page limit when loading conversation history.
    pub list_messages_limit: u64,
    /// Whether SQLite `PRAGMA integrity_check` runs on startup.
    pub integrity_check_on_open: bool,
    /// Persist improved autotune profiles into SQLite `app_state`.
    pub persist_autotune_profile: bool,
}

impl Default for StorageTuning {
    fn default() -> Self {
        Self {
            busy_timeout_ms: 5000,
            max_connections: 8,
            state_flush_cadence_secs: 5,
            wal_autocheckpoint_pages: 1000,
            cache_size_kib: 4096,
            list_messages_limit: 100,
            integrity_check_on_open: true,
            persist_autotune_profile: true,
        }
    }
}

/// Library, calendar, signals, TTS, and progress parameters (10 points).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OperationsTuning {
    /// Target character length per ingested `~/library` chunk.
    pub library_chunk_chars: u64,
    /// Overlapping character window between library chunks.
    pub library_chunk_overlap_chars: u64,
    /// Library directory scan cadence in seconds.
    pub library_scan_cadence_secs: u64,
    /// Maximum ingestible file size in MiB.
    pub library_max_file_mb: u64,
    /// Calendar lookahead window injected into operational prompt block.
    pub calendar_lookahead_hours: u64,
    /// Max tokens allocated to active Signals in context.
    #[serde(alias = "beacons_context_token_budget")]
    pub signals_context_token_budget: u64,
    /// Weight applied to historical signal dismiss ratio during salience scoring.
    #[serde(alias = "beacons_dismiss_penalty_weight")]
    pub signals_dismiss_penalty_weight: f64,
    /// Scale of persona PAD mood modulation on non-urgent signal salience.
    #[serde(alias = "beacons_mood_influence_scale")]
    pub signals_mood_influence_scale: f64,
    /// Default TTS speaking rate multiplier.
    pub tts_default_rate: f64,
    /// Delay before background progress toast/window becomes visible.
    pub progress_visibility_threshold_ms: u64,
}

impl Default for OperationsTuning {
    fn default() -> Self {
        Self {
            library_chunk_chars: 1200,
            library_chunk_overlap_chars: 150,
            library_scan_cadence_secs: 10,
            library_max_file_mb: 64,
            calendar_lookahead_hours: 24,
            signals_context_token_budget: 400,
            signals_dismiss_penalty_weight: 0.25,
            signals_mood_influence_scale: 0.05,
            tts_default_rate: 1.0,
            progress_visibility_threshold_ms: 300,
        }
    }
}

/// Autotuner meta-control parameters (8 points).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutotuneControlTuning {
    /// Enables automatic parameter exploration on heartbeat intervals.
    pub enabled: bool,
    /// Number of heartbeats between autotuner cycles (default `5`).
    pub heartbeat_cadence: u64,
    /// Weight of throughput score inside the composite objective.
    pub throughput_weight: f64,
    /// Weight of accuracy score inside the composite objective.
    pub accuracy_weight: f64,
    /// Fractional step size within bounds when proposing a candidate value.
    pub exploration_step_scale: f64,
    /// Minimum relative percent gain to promote a trial to `best_config`.
    pub min_improvement_pct: f64,
    /// Relative percent drop triggering automatic rollback of the last trial.
    pub rollback_regression_pct: f64,
    /// Enables lightweight CPU matmul probing during autotune evaluation cycles.
    pub microbench_enabled: bool,
}

impl Default for AutotuneControlTuning {
    fn default() -> Self {
        Self {
            enabled: true,
            heartbeat_cadence: 5,
            throughput_weight: 0.5,
            accuracy_weight: 0.5,
            exploration_step_scale: 0.15,
            min_improvement_pct: 0.25,
            rollback_regression_pct: 2.0,
            microbench_enabled: true,
        }
    }
}
