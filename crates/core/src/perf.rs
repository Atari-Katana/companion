//! Permanent, low-overhead request lifecycle performance instrumentation (`LifecycleStage`).
//!
//! 1. Responsibility: Records monotonic-clock timings for all 17 request lifecycle stages without capturing PII.
//! 2. Why it exists: Decomposes TTFT, pre-inference overhead, inference wait, and decode ITL across Companion.
//! 3. Architectural boundaries: Domain Core; zero HTTP, SQLite, or UI dependencies.
//! 4. Dependencies: `serde`, `std::time::Instant`.
//! 5. Relationships: Populated by `companion-engine` and `companion` runtime; aggregated by benchmarks and diagnostics.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{ConversationId, PersonaId, TurnId};

const DEFAULT_TRACE_CAPACITY: usize = 512;

/// Canonical 17-stage request lifecycle milestones for a Companion conversation turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleStage {
    /// Enqueue and lane worker wakeup waiting time before execution starts.
    MessageIngestion,
    /// User message persistence, auto-rename check, and conversation history lookup.
    SessionLookup,
    /// Active persona system prompt and identity lookup.
    PersonaLoading,
    /// Engram semantic/hybrid recall plus operational schedule and signals retrieval.
    MemoryRetrieval,
    /// Pre-turn synchronous affect update and/or post-turn LLM emotional appraisal.
    EmotionalAppraisal,
    /// Full context budget packing and assistant streaming row initialization.
    ContextAssembly,
    /// Token budget estimation calls executed during context assembly.
    TokenCounting,
    /// Building the typed `ChatRequest` parameters and stop sequences.
    PromptConstruction,
    /// Serializing `WireChatBody` to JSON payload bytes.
    PromptSerialization,
    /// HTTP dispatch await until response status/headers return from Dreadnought.
    InferenceDispatch,
    /// Connection pool / socket acquisition metadata during dispatch.
    ConnectionReuse,
    /// Time up to receipt of the first content/reasoning token from the inference stream.
    FirstTokenReceipt,
    /// Forwarding and emitting the first token to client/UI event receivers.
    FirstTokenDelivery,
    /// Streaming envelope from first token delivery until stream end.
    SubsequentTokenDelivery,
    /// Terminal SSE stream completion (`[DONE]`/EOF/fallback) before DB finalization.
    ResponseCompletion,
    /// Terminal SQLite completion update, telemetry recording, and `StreamFinished` delivery.
    TurnFinalization,
    /// Post-turn classification, LLM fact extraction, embedding, and Engram persistence.
    MemoryPersistence,
}

impl LifecycleStage {
    /// Ordered slice of all 17 canonical lifecycle stages.
    pub const ALL: [Self; 17] = [
        Self::MessageIngestion,
        Self::SessionLookup,
        Self::PersonaLoading,
        Self::MemoryRetrieval,
        Self::EmotionalAppraisal,
        Self::ContextAssembly,
        Self::TokenCounting,
        Self::PromptConstruction,
        Self::PromptSerialization,
        Self::InferenceDispatch,
        Self::ConnectionReuse,
        Self::FirstTokenReceipt,
        Self::FirstTokenDelivery,
        Self::SubsequentTokenDelivery,
        Self::ResponseCompletion,
        Self::TurnFinalization,
        Self::MemoryPersistence,
    ];

    /// Stable machine-readable snake_case identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MessageIngestion => "message_ingestion",
            Self::SessionLookup => "session_lookup",
            Self::PersonaLoading => "persona_loading",
            Self::MemoryRetrieval => "memory_retrieval",
            Self::EmotionalAppraisal => "emotional_appraisal",
            Self::ContextAssembly => "context_assembly",
            Self::TokenCounting => "token_counting",
            Self::PromptConstruction => "prompt_construction",
            Self::PromptSerialization => "prompt_serialization",
            Self::InferenceDispatch => "inference_dispatch",
            Self::ConnectionReuse => "connection_reuse",
            Self::FirstTokenReceipt => "first_token_receipt",
            Self::FirstTokenDelivery => "first_token_delivery",
            Self::SubsequentTokenDelivery => "subsequent_token_delivery",
            Self::ResponseCompletion => "response_completion",
            Self::TurnFinalization => "turn_finalization",
            Self::MemoryPersistence => "memory_persistence",
        }
    }

    /// Human-readable display label matching lifecycle reporting tables.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::MessageIngestion => "Message ingestion",
            Self::SessionLookup => "Session lookup",
            Self::PersonaLoading => "Persona loading",
            Self::MemoryRetrieval => "Memory retrieval",
            Self::EmotionalAppraisal => "Emotional appraisal",
            Self::ContextAssembly => "Context assembly",
            Self::TokenCounting => "Token counting",
            Self::PromptConstruction => "Prompt construction",
            Self::PromptSerialization => "Prompt serialization",
            Self::InferenceDispatch => "Inference dispatch",
            Self::ConnectionReuse => "Connection reuse",
            Self::FirstTokenReceipt => "First-token receipt",
            Self::FirstTokenDelivery => "First-token delivery",
            Self::SubsequentTokenDelivery => "Subsequent token delivery",
            Self::ResponseCompletion => "Response completion",
            Self::TurnFinalization => "Turn finalization",
            Self::MemoryPersistence => "Memory persistence",
        }
    }
}

/// Monotonic nanosecond timing observation for a single stage execution (zero PII).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageTiming {
    /// Lifecycle stage recorded.
    pub stage: LifecycleStage,
    /// Monotonic start offset in nanoseconds relative to turn start `t0`.
    pub start_ns: u64,
    /// Monotonic completion offset in nanoseconds relative to turn start `t0`.
    pub end_ns: u64,
    /// Total inclusive elapsed nanoseconds (`end_ns - start_ns`, or accumulated active work).
    pub elapsed_ns: u64,
    /// Exclusive nanoseconds after subtracting nested child stages.
    pub exclusive_ns: u64,
    /// Whether the stage succeeded.
    pub ok: bool,
    /// Whether the stage observed cancellation.
    pub cancelled: bool,
    /// Queue or lock waiting nanoseconds where applicable.
    pub queue_wait_ns: u64,
    /// Short non-sensitive operation tag (never conversation or memory content).
    pub op_id: Option<String>,
}

/// Complete monotonic timing profile for one Companion turn.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnLifecycleTrace {
    /// Unique turn correlation ID.
    pub turn_id: TurnId,
    /// Owning conversation ID.
    pub conversation_id: ConversationId,
    /// Owning persona ID.
    pub persona_id: PersonaId,
    /// Execution path label (`"standard"`, `"agent"`, or `"verified"`).
    pub mode: String,
    /// Whether the overall turn completed successfully.
    pub ok: bool,
    /// Whether the turn ended cancelled.
    pub cancelled: bool,
    /// Reported prompt tokens when inference usage arrived.
    pub prompt_tokens: Option<u32>,
    /// Reported completion tokens when inference usage arrived.
    pub completion_tokens: Option<u32>,
    /// Number of Engram facts injected into context.
    pub recalled_facts: usize,
    /// Number of stored messages fetched for history packing.
    pub history_loaded: usize,
    /// Number of historical turns retained in prompt context.
    pub history_retained: usize,
    /// Total pre-inference wall duration up to `InferenceDispatch` completion (`ns`).
    pub pre_inference_ns: u64,
    /// Wall duration from turn submission (`t0`) until client `FirstTokenDelivery` (`ns`).
    pub ttft_ns: Option<u64>,
    /// Total foreground turn duration through `TurnFinalization` (`ns`).
    pub total_ns: u64,
    /// Wire inter-token latencies observed at `drive_sse_stream` socket read (`µs`).
    pub server_itl_us: Vec<u32>,
    /// Engine parse + channel forwarding overhead per chunk (`µs`).
    pub engine_overhead_us: Vec<u32>,
    /// Individual stage records recorded across this turn.
    pub stages: Vec<StageTiming>,
}

/// Distribution summary (in milliseconds) for one lifecycle stage across turns.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageStats {
    /// Stage summarized.
    pub stage: LifecycleStage,
    /// Human-readable stage title.
    pub label: String,
    /// Number of turns recording this stage.
    pub count: usize,
    /// Mean inclusive duration (`ms`).
    pub mean_ms: f64,
    /// Median inclusive duration (`ms`).
    pub median_ms: f64,
    /// 95th-percentile inclusive duration (`ms`).
    pub p95_ms: f64,
    /// 99th-percentile inclusive duration (`ms`).
    pub p99_ms: f64,
    /// Mean exclusive duration (`ms`).
    pub exclusive_mean_ms: f64,
    /// Median exclusive duration (`ms`).
    pub exclusive_median_ms: f64,
    /// 95th-percentile exclusive duration (`ms`).
    pub exclusive_p95_ms: f64,
    /// 99th-percentile exclusive duration (`ms`).
    pub exclusive_p99_ms: f64,
    /// Non-zero queue wait mean (`ms`).
    pub queue_wait_mean_ms: f64,
}

/// Aggregated multi-turn report over captured [`TurnLifecycleTrace`] samples.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LifecycleReport {
    /// Total captured traces included in the aggregation.
    pub turn_count: usize,
    /// Per-stage latency distributions across all 17 stages.
    pub stages: Vec<StageStats>,
    /// Mean pre-inference Companion work (`ms`).
    pub pre_inference_mean_ms: f64,
    /// Mean TTFT observed across traced turns (`ms`).
    pub ttft_mean_ms: f64,
    /// Pooled server-wire inter-token latency summary (`ms`).
    pub server_itl_p50_ms: f64,
    /// 95th-percentile server-wire inter-token latency (`ms`).
    pub server_itl_p95_ms: f64,
    /// 99th-percentile server-wire inter-token latency (`ms`).
    pub server_itl_p99_ms: f64,
    /// Mean engine SSE parse + dispatch overhead per chunk (`µs`).
    pub engine_overhead_mean_us: f64,
}

/// Low-overhead thread-safe ring collector for turn lifecycle traces.
#[derive(Debug)]
pub struct PerfRecorder {
    enabled: AtomicBool,
    capacity: usize,
    traces: Mutex<VecDeque<TurnLifecycleTrace>>,
}

impl Default for PerfRecorder {
    fn default() -> Self {
        Self::new(DEFAULT_TRACE_CAPACITY)
    }
}

impl PerfRecorder {
    /// Creates a new recorder holding up to `capacity` recent turn traces.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(16);
        Self {
            enabled: AtomicBool::new(true),
            capacity: cap,
            traces: Mutex::new(VecDeque::with_capacity(cap)),
        }
    }

    /// Enables or disables lifecycle trace storage.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
    }

    /// Returns whether trace recording is currently active.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    /// Clears all buffered traces (useful between isolated benchmark phases).
    pub fn clear(&self) {
        if let Ok(mut guard) = self.traces.lock() {
            guard.clear();
        }
    }

    /// Appends a completed turn trace to the ring buffer.
    pub fn record_turn(&self, trace: TurnLifecycleTrace) {
        if !self.is_enabled() {
            return;
        }
        if let Ok(mut guard) = self.traces.lock() {
            if guard.len() >= self.capacity {
                guard.pop_front();
            }
            guard.push_back(trace);
        }
    }

    /// Appends asynchronous post-turn stages (`EmotionalAppraisal`, `MemoryPersistence`) to an existing trace.
    pub fn append_post_turn_stages(&self, turn_id: TurnId, extra: Vec<StageTiming>) {
        if !self.is_enabled() || extra.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.traces.lock()
            && let Some(trace) = guard.iter_mut().rev().find(|t| t.turn_id == turn_id)
        {
            trace.stages.extend(extra);
        }
    }

    /// Returns a cloned snapshot of buffered traces in chronological order.
    #[must_use]
    pub fn snapshot_traces(&self) -> Vec<TurnLifecycleTrace> {
        self.traces
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Computes inclusive and exclusive percentile breakdowns across buffered traces.
    #[must_use]
    pub fn aggregate_report(&self) -> LifecycleReport {
        let traces = self.snapshot_traces();
        aggregate_traces(&traces)
    }
}

/// Converts a `Duration` since `t0` into clamped `u64` nanoseconds.
#[inline]
#[must_use]
pub fn elapsed_ns(since: Duration) -> u64 {
    u64::try_from(since.as_nanos()).unwrap_or(u64::MAX)
}

/// Helper converting an instant pair `(t0, ts)` into offset nanoseconds.
#[inline]
#[must_use]
pub fn offset_ns(t0: Instant, ts: Instant) -> u64 {
    elapsed_ns(ts.saturating_duration_since(t0))
}

/// Aggregates a slice of [`TurnLifecycleTrace`] into stage and ITL distributions.
#[must_use]
pub fn aggregate_traces(traces: &[TurnLifecycleTrace]) -> LifecycleReport {
    let mut stages = Vec::with_capacity(LifecycleStage::ALL.len());
    for &stage in &LifecycleStage::ALL {
        let mut inc_ms = Vec::new();
        let mut exc_ms = Vec::new();
        let mut q_ms = Vec::new();
        for t in traces {
            for s in &t.stages {
                if s.stage == stage {
                    inc_ms.push(s.elapsed_ns as f64 / 1_000_000.0);
                    exc_ms.push(s.exclusive_ns as f64 / 1_000_000.0);
                    q_ms.push(s.queue_wait_ns as f64 / 1_000_000.0);
                }
            }
        }
        stages.push(StageStats {
            stage,
            label: stage.label().to_owned(),
            count: inc_ms.len(),
            mean_ms: mean(&inc_ms),
            median_ms: percentile(&mut inc_ms, 50.0),
            p95_ms: percentile(&mut inc_ms, 95.0),
            p99_ms: percentile(&mut inc_ms, 99.0),
            exclusive_mean_ms: mean(&exc_ms),
            exclusive_median_ms: percentile(&mut exc_ms, 50.0),
            exclusive_p95_ms: percentile(&mut exc_ms, 95.0),
            exclusive_p99_ms: percentile(&mut exc_ms, 99.0),
            queue_wait_mean_ms: mean(&q_ms),
        });
    }

    let pre_vals: Vec<f64> = traces
        .iter()
        .map(|t| t.pre_inference_ns as f64 / 1_000_000.0)
        .collect();
    let ttft_vals: Vec<f64> = traces
        .iter()
        .filter_map(|t| t.ttft_ns.map(|v| v as f64 / 1_000_000.0))
        .collect();
    let mut itl_ms: Vec<f64> = traces
        .iter()
        .flat_map(|t| t.server_itl_us.iter().map(|&u| f64::from(u) / 1_000.0))
        .collect();
    let ovh_us: Vec<f64> = traces
        .iter()
        .flat_map(|t| t.engine_overhead_us.iter().map(|&u| f64::from(u)))
        .collect();

    LifecycleReport {
        turn_count: traces.len(),
        stages,
        pre_inference_mean_ms: mean(&pre_vals),
        ttft_mean_ms: mean(&ttft_vals),
        server_itl_p50_ms: percentile(&mut itl_ms, 50.0),
        server_itl_p95_ms: percentile(&mut itl_ms, 95.0),
        server_itl_p99_ms: percentile(&mut itl_ms, 99.0),
        engine_overhead_mean_us: mean(&ovh_us),
    }
}

fn mean(vals: &[f64]) -> f64 {
    if vals.is_empty() {
        0.0
    } else {
        vals.iter().sum::<f64>() / vals.len() as f64
    }
}

fn percentile(vals: &mut [f64], p: f64) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(f64::total_cmp);
    let idx = ((vals.len() - 1) as f64 * (p / 100.0)).round() as usize;
    vals[idx.min(vals.len() - 1)]
}
