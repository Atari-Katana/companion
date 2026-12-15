//! Structured [`TuningConfig`] holding all 108 typed autotune fields and defaults.

use serde::{Deserialize, Serialize};

use super::{TunableValue, access_a, access_b};

/// Current schema version for persisted autotuning profiles.
pub const CURRENT_PROFILE_VERSION: u32 = 2;

/// Complete 108-point Companion runtime tuning configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TuningConfig {
    /// Profile schema version (`0` for legacy unversioned profiles).
    #[serde(default)]
    pub profile_version: u32,
    /// Engine client sampling, timeout, and pool settings (14 points).
    pub engine: EngineTuning,
    /// Context packing, estimator, and classifier settings (13 points).
    pub context: ContextTuning,
    /// Memory recall, BGE threading, and consolidation settings (14 points).
    pub memory: MemoryTuning,
    /// Emotion appraisal and affective dynamics settings (10 points).
    pub emotion: EmotionTuning,
    /// Chain of Verification step budgets and sampling settings (11 points).
    pub verify: VerifyTuning,
    /// Rig agent execution caps and safety settings (10 points).
    pub agents: AgentsTuning,
    /// Async turn pipeline scheduling and preemption settings (10 points).
    pub pipeline: PipelineTuning,
    /// SQLite connection, cache, and persistence settings (8 points).
    pub storage: StorageTuning,
    /// Library, calendar, beacons, TTS, and progress settings (10 points).
    pub operations: OperationsTuning,
    /// Autotuner meta-control settings including 5-heartbeat cadence (8 points).
    pub autotune: AutotuneControlTuning,
}

impl Default for TuningConfig {
    fn default() -> Self {
        Self {
            profile_version: CURRENT_PROFILE_VERSION,
            engine: EngineTuning::default(),
            context: ContextTuning::default(),
            memory: MemoryTuning::default(),
            emotion: EmotionTuning::default(),
            verify: VerifyTuning::default(),
            agents: AgentsTuning::default(),
            pipeline: PipelineTuning::default(),
            storage: StorageTuning::default(),
            operations: OperationsTuning::default(),
            autotune: AutotuneControlTuning::default(),
        }
    }
}

impl TuningConfig {
    /// Clamps every field across all 10 domains into its descriptor bounds and removes non-finite floats.
    pub fn clamp_all(&mut self) {
        access_a::clamp_a(self);
        access_b::clamp_b(self);
    }

    /// Reads the current typed value for `key`, if `key` is in the 108-point catalog.
    #[must_use]
    pub fn get_value(&self, key: &str) -> Option<TunableValue> {
        access_a::get_a(self, key).or_else(|| access_b::get_b(self, key))
    }

    /// Sets `key` after checking exact type and descriptor bounds; returns `Err` if invalid.
    pub fn set_value(&mut self, key: &str, value: TunableValue) -> Result<(), String> {
        if let Some(res) = access_a::set_a(self, key, value) {
            return res;
        }
        if let Some(res) = access_b::set_b(self, key, value) {
            return res;
        }
        Err(format!("unknown autotune key `{key}`"))
    }

    /// Serializes this tuning profile to compact JSON.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// Deserializes a JSON tuning profile and clamps every field into valid bounds.
    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        let mut cfg: Self = serde_json::from_str(raw)?;
        cfg.clamp_all();
        Ok(cfg)
    }
}

/// Dreadnought inference engine tuning parameters (14 points).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineTuning {
    /// Default conversational sampling temperature.
    pub chat_temperature: f64,
    /// Default nucleus sampling top-p.
    pub chat_top_p: f64,
    /// Presence penalty preventing repetitive phrasing.
    pub chat_presence_penalty: f64,
    /// Frequency penalty discouraging token repetition.
    pub chat_frequency_penalty: f64,
    /// Default completion token cap for streaming turns.
    pub chat_max_completion_tokens: u64,
    /// HTTP TCP connect timeout in seconds.
    pub connect_timeout_secs: u64,
    /// Non-streaming request timeout in seconds.
    pub request_timeout_secs: u64,
    /// Idle gap timeout between SSE stream chunks in seconds.
    pub stream_idle_timeout_secs: u64,
    /// Health probe HTTP request timeout in seconds.
    pub health_probe_timeout_secs: u64,
    /// Exact input token counter request timeout in seconds.
    pub token_count_timeout_secs: u64,
    /// Bounded SSE stream event channel capacity.
    pub sse_channel_capacity: u64,
    /// Max idle HTTP sockets retained per host.
    pub http_pool_max_idle_per_host: u64,
    /// HTTP pool idle socket expiration in seconds.
    pub http_pool_idle_timeout_secs: u64,
    /// Background health probe interval in seconds.
    pub health_probe_cadence_secs: u64,
}

impl Default for EngineTuning {
    fn default() -> Self {
        Self {
            chat_temperature: 0.7,
            chat_top_p: 0.9,
            chat_presence_penalty: 0.15,
            chat_frequency_penalty: 0.0,
            chat_max_completion_tokens: 1536,
            connect_timeout_secs: 5,
            request_timeout_secs: 180,
            stream_idle_timeout_secs: 60,
            health_probe_timeout_secs: 5,
            token_count_timeout_secs: 5,
            sse_channel_capacity: 128,
            http_pool_max_idle_per_host: 8,
            http_pool_idle_timeout_secs: 90,
            health_probe_cadence_secs: 15,
        }
    }
}

/// Context budgeting and classifier tuning parameters (13 points).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextTuning {
    /// Fallback max context window when model metadata omits it.
    pub default_max_tokens: u64,
    /// Reserved output token headroom in prompt packing.
    pub completion_reserve_tokens: u64,
    /// Percentage budget allocated to operational alerts/schedule.
    pub operational_pct: u64,
    /// Percentage budget allocated to Engram memory & library facts.
    pub memory_pct: u64,
    /// Reserve divisor used for small context windows (`<= 2048`).
    pub small_window_reserve_divisor: u64,
    /// Initial chars-per-token ratio in thousandths.
    pub cpt_default_milli: u64,
    /// EMA smoothing factor for observed prompt token calibration.
    pub cpt_ema_alpha: f64,
    /// Exact-count prompt cache entry capacity.
    pub token_cache_capacity: u64,
    /// Max prompt byte size eligible for exact-count caching.
    pub token_cache_max_bytes: u64,
    /// Confidence threshold below which deterministic turns are uncertain.
    pub classifier_uncertainty_threshold: f64,
    /// Minimum word count to invoke post-turn Dreadnought classification.
    pub classifier_llm_min_words: u64,
    /// Completion token cap for post-turn Dreadnought classification.
    pub classifier_llm_max_tokens: u64,
    /// Minimum reserved tokens for recent conversation turns.
    pub history_min_tokens: u64,
}

impl Default for ContextTuning {
    fn default() -> Self {
        Self {
            default_max_tokens: 8192,
            completion_reserve_tokens: 1024,
            operational_pct: 12,
            memory_pct: 25,
            small_window_reserve_divisor: 4,
            cpt_default_milli: 3800,
            cpt_ema_alpha: 0.25,
            token_cache_capacity: 256,
            token_cache_max_bytes: 8192,
            classifier_uncertainty_threshold: 0.65,
            classifier_llm_min_words: 4,
            classifier_llm_max_tokens: 48,
            history_min_tokens: 64,
        }
    }
}

/// Engram memory and embedding execution parameters (14 points).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryTuning {
    /// Maximum recalled facts injected per turn.
    pub recall_max_results: u64,
    /// Minimum vector similarity threshold for persona recall.
    pub recall_min_score: f64,
    /// Minimum vector similarity threshold for library recall.
    pub library_recall_min_score: f64,
    /// LRU cache capacity in `HybridEmbedder`.
    pub embedding_cache_capacity: u64,
    /// Max worker threads used by CPU BGE matmul layers.
    pub bge_max_threads: u64,
    /// Minimum output dimension before multi-threaded BGE matmul engages.
    pub bge_parallel_min_out_dim: u64,
    /// Minimum sequence length before multi-threaded BGE matmul engages.
    pub bge_parallel_min_seq_len: u64,
    /// Maximum token sequence length fed into BGE forward passes.
    pub bge_max_seq_len: u64,
    /// Timeout for remote HTTP `/v1/embeddings` calls in seconds.
    pub http_embed_timeout_secs: u64,
    /// SQLite page size when iterating persona facts.
    pub fact_page_limit: u64,
    /// Minimum conversation facts before consolidation summarizes.
    pub consolidation_summarize_threshold: u64,
    /// Minimum new knowledge facts before consolidation reflects.
    pub consolidation_reflect_min_facts: u64,
    /// Background memory consolidation interval in seconds.
    pub consolidation_cadence_secs: u64,
    /// Dimensionality of fallback lexical feature hashing.
    pub lexical_dims: u64,
}

impl Default for MemoryTuning {
    fn default() -> Self {
        Self {
            recall_max_results: 8,
            recall_min_score: 0.05,
            library_recall_min_score: 0.05,
            embedding_cache_capacity: 64,
            bge_max_threads: 8,
            bge_parallel_min_out_dim: 128,
            bge_parallel_min_seq_len: 2,
            bge_max_seq_len: 512,
            http_embed_timeout_secs: 30,
            fact_page_limit: 200,
            consolidation_summarize_threshold: 25,
            consolidation_reflect_min_facts: 5,
            consolidation_cadence_secs: 300,
            lexical_dims: 256,
        }
    }
}

/// Post-turn emotion appraisal and PAD dynamics parameters (10 points).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmotionTuning {
    /// Clamped magnitude limit per LLM PAD delta axis.
    pub max_appraisal_delta: f64,
    /// Completion token cap for post-turn LLM appraisal.
    pub appraisal_max_tokens: u64,
    /// Sampling temperature for post-turn LLM appraisal.
    pub appraisal_temperature: f64,
    /// Minimum non-empty character count to run LLM appraisal.
    pub appraisal_min_chars: u64,
    /// Background PAD decay tick cadence in seconds.
    pub tick_cadence_secs: u64,
    /// Multiplier applied to heuristic user affect impulse.
    pub user_affect_scale: f64,
    /// Extra arousal/pleasure weight when exchange triggers memory cues.
    pub memory_cue_boost: f64,
    /// Affective baseline decay half-life in seconds.
    pub decay_half_life_secs: u64,
    /// Cadence for flushing dirty emotion snapshots to SQLite.
    pub flush_dirty_cadence_secs: u64,
    /// Master toggle for post-turn LLM emotional appraisal.
    pub appraisal_enabled: bool,
}

impl Default for EmotionTuning {
    fn default() -> Self {
        Self {
            max_appraisal_delta: 0.35,
            appraisal_max_tokens: 64,
            appraisal_temperature: 0.0,
            appraisal_min_chars: 1,
            tick_cadence_secs: 1,
            user_affect_scale: 1.0,
            memory_cue_boost: 0.12,
            decay_half_life_secs: 120,
            flush_dirty_cadence_secs: 5,
            appraisal_enabled: true,
        }
    }
}

/// Chain of Verification execution parameters (11 points).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VerifyTuning {
    /// Max verification questions generated per turn.
    pub max_questions: u64,
    /// Max evidence snippets gathered per question.
    pub max_evidence_per_question: u64,
    /// General token limit per CoV step.
    pub max_tokens_per_step: u64,
    /// Token cap for CoV Step 1 initial draft generation.
    pub step1_draft_max_tokens: u64,
    /// Token cap for CoV Step 2 question planning.
    pub step2_plan_max_tokens: u64,
    /// Token cap for CoV Step 3 blind QA answers.
    pub step3_qa_max_tokens: u64,
    /// Token cap for CoV Step 4 discrepancy cross-checking.
    pub step4_crosscheck_max_tokens: u64,
    /// Token cap for CoV Step 6 final revision.
    pub step6_revise_max_tokens: u64,
    /// Sampling temperature for CoV verification steps.
    pub temperature: f64,
    /// Reserved evidence slots for app schedule/beacons state.
    pub app_evidence_reserved_slots: u64,
    /// Number of prior turns considered as CoV evidence.
    pub recent_history_evidence_turns: u64,
}

impl Default for VerifyTuning {
    fn default() -> Self {
        Self {
            max_questions: 5,
            max_evidence_per_question: 4,
            max_tokens_per_step: 512,
            step1_draft_max_tokens: 2048,
            step2_plan_max_tokens: 512,
            step3_qa_max_tokens: 512,
            step4_crosscheck_max_tokens: 512,
            step6_revise_max_tokens: 2048,
            temperature: 0.1,
            app_evidence_reserved_slots: 2,
            recent_history_evidence_turns: 6,
        }
    }
}

pub use super::config_extra::{
    AgentsTuning, AutotuneControlTuning, OperationsTuning, PipelineTuning, StorageTuning,
};
