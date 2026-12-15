#![forbid(unsafe_code)]
//! Live runtime autotuning catalog, configuration store, and telemetry snapshot primitives.
//!
//! 1. Responsibility: Defines 108 canonical [`TunableDescriptor`] entries across 10 domains, live [`TuningConfig`], and [`TuningTelemetry`].
//! 2. Why it exists: Enables closed-loop runtime adaptation every 5 heartbeats for throughput and accuracy without restarts.
//! 3. Architectural boundaries: Pure domain core (`companion-core`); zero async runtime or SQLite dependencies.
//! 4. Dependencies: `serde`, `serde_json`, `std::sync`.
//! 5. Relationships: Consumed by `companion-autotune` and read across `engine`, `context`, `memory`, `emotion`, `verify`, `agents`, `beacons`, and `app`.

mod access_a;
mod access_b;
mod catalog_a;
mod catalog_b;
mod catalog_c;
mod config;
mod config_extra;
mod telemetry;

use std::sync::{Arc, LazyLock, RwLock};

pub use config::{
    AgentsTuning, AutotuneControlTuning, CURRENT_PROFILE_VERSION, ContextTuning, EmotionTuning,
    EngineTuning, MemoryTuning, OperationsTuning, PipelineTuning, StorageTuning, TuningConfig,
    VerifyTuning,
};
pub use telemetry::{TelemetrySnapshot, TuningTelemetry};

/// Companion subsystem domains covered by the autotuning catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TuningDomain {
    /// Dreadnought client sampling, timeouts, channels, and pooling.
    Engine,
    /// Prompt budgeting, token calibration, and persistence classification.
    Context,
    /// Engram recall, hybrid/BGE embeddings, and memory consolidation.
    Memory,
    /// Post-turn LLM emotional appraisal and PAD dynamics.
    Emotion,
    /// Seven-step Chain of Verification token budgets and sampling.
    Verify,
    /// Multi-turn Rig agent bounds and tool safety parameters.
    Agents,
    /// Post-turn async scheduling, preemption, and tokio/channel sizing.
    Pipeline,
    /// SQLite pool, WAL parameters, and profile persistence toggles.
    Storage,
    /// Library ingestion, calendar lookahead, beacons salience, TTS, and progress.
    Operations,
    /// Autotuner meta-parameters (5-heartbeat cadence, objective weights, rollback).
    Autotune,
}

impl TuningDomain {
    /// Returns all 10 domains in canonical order.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[
            Self::Engine,
            Self::Context,
            Self::Memory,
            Self::Emotion,
            Self::Verify,
            Self::Agents,
            Self::Pipeline,
            Self::Storage,
            Self::Operations,
            Self::Autotune,
        ]
    }

    /// Stable snake_case identifier for display and reporting.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Engine => "engine",
            Self::Context => "context",
            Self::Memory => "memory",
            Self::Emotion => "emotion",
            Self::Verify => "verify",
            Self::Agents => "agents",
            Self::Pipeline => "pipeline",
            Self::Storage => "storage",
            Self::Operations => "operations",
            Self::Autotune => "autotune",
        }
    }
}

/// Primary optimization objective associated with an autotune point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TuningObjective {
    /// Primarily improves latency, tokens/sec, or queueing efficiency.
    Throughput,
    /// Primarily improves output fidelity, recall relevance, or verification rigor.
    Accuracy,
    /// Balances throughput and accuracy jointly.
    Balanced,
}

/// Inclusive allowed range or boolean constraint for a tunable point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TunableBounds {
    /// Unsigned integer range (`min..=max`).
    UintRange {
        /// Minimum inclusive bound.
        min: u64,
        /// Maximum inclusive bound.
        max: u64,
    },
    /// Floating-point range (`min..=max`).
    FloatRange {
        /// Minimum inclusive bound.
        min: f64,
        /// Maximum inclusive bound.
        max: f64,
    },
    /// Boolean flag.
    Bool,
}

/// Typed runtime value read from or written to [`TuningConfig`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TunableValue {
    /// Unsigned integer value.
    Uint(u64),
    /// Floating-point value.
    Float(f64),
    /// Boolean flag value.
    Bool(bool),
}

/// Immutable metadata descriptor for a single Companion autotune point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TunableDescriptor {
    /// Canonical dot-separated key (e.g. `"engine.chat_temperature"`).
    pub key: &'static str,
    /// Owning subsystem domain.
    pub domain: TuningDomain,
    /// Logical tuner family grouping related knobs.
    pub family: &'static str,
    /// Primary optimization target for this knob.
    pub objective: TuningObjective,
    /// Valid value constraints enforced on assignment and clamping.
    pub bounds: TunableBounds,
    /// Whether changes take effect live without restarting `AppRuntime`.
    pub live_mutable: bool,
    /// Human-readable description of the knob's behavior.
    pub description: &'static str,
}

pub(crate) const fn desc(
    key: &'static str,
    domain: TuningDomain,
    family: &'static str,
    objective: TuningObjective,
    bounds: TunableBounds,
    live_mutable: bool,
    description: &'static str,
) -> TunableDescriptor {
    TunableDescriptor {
        key,
        domain,
        family,
        objective,
        bounds,
        live_mutable,
        description,
    }
}

static ALL_DESCRIPTORS: LazyLock<Vec<TunableDescriptor>> = LazyLock::new(|| {
    let mut all = Vec::with_capacity(
        catalog_a::DESCRIPTORS_A.len()
            + catalog_b::DESCRIPTORS_B.len()
            + catalog_c::DESCRIPTORS_C.len(),
    );
    all.extend_from_slice(catalog_a::DESCRIPTORS_A);
    all.extend_from_slice(catalog_b::DESCRIPTORS_B);
    all.extend_from_slice(catalog_c::DESCRIPTORS_C);
    all
});

static LIVE_TUNING: LazyLock<RwLock<Arc<TuningConfig>>> =
    LazyLock::new(|| RwLock::new(Arc::new(TuningConfig::default())));

static GLOBAL_TELEMETRY: LazyLock<TuningTelemetry> = LazyLock::new(TuningTelemetry::default);

/// Returns the complete slice of all canonical Companion autotune descriptors (`>= 100`).
#[must_use]
pub fn all_descriptors() -> &'static [TunableDescriptor] {
    ALL_DESCRIPTORS.as_slice()
}

/// Looks up a [`TunableDescriptor`] by its canonical dot-separated key.
#[must_use]
pub fn descriptor_by_key(key: &str) -> Option<&'static TunableDescriptor> {
    ALL_DESCRIPTORS.iter().find(|d| d.key == key)
}

/// Returns a cheap `Arc` snapshot of the currently installed [`TuningConfig`].
#[must_use]
pub fn current_tuning() -> Arc<TuningConfig> {
    LIVE_TUNING
        .read()
        .map(|g| Arc::clone(&g))
        .unwrap_or_else(|e| Arc::clone(&e.into_inner()))
}

/// Validates/clamps `cfg` and atomically installs it as the live runtime tuning profile.
pub fn install_tuning(mut cfg: TuningConfig) {
    cfg.clamp_all();
    let arc = Arc::new(cfg);
    match LIVE_TUNING.write() {
        Ok(mut guard) => *guard = arc,
        Err(mut poisoned) => **poisoned.get_mut() = arc,
    }
}

/// Resets the global live tuning profile back to compiled defaults.
pub fn reset_tuning() {
    install_tuning(TuningConfig::default());
}

/// Returns the shared process-wide [`TuningTelemetry`] accumulator.
#[must_use]
pub fn global_telemetry() -> &'static TuningTelemetry {
    &GLOBAL_TELEMETRY
}
