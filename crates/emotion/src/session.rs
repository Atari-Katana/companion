//! Persona-scoped emotion engine lifecycle, heartbeat progression, and snapshot persistence.
//!
//! 1. Responsibility: Wraps `atrium_emotion::EmotionEngine` per persona with snapshot save/restore.
//! 2. Why it exists: Guarantees atomic isolation of emotional state across persona switches.
//! 3. Architectural boundaries: Service state wrapper; exposes inspector DTOs and prompt prose.
//! 4. Dependencies: `atrium-emotion`, `companion-core`, `serde`, `serde_json`, `thiserror`.
//! 5. Relationships: Owned by `ActivePersonaSession` in `crates/persona`, updated by `heartbeat` and turns.

use atrium_emotion::{
    CompoundContext, DriftParams, EmotionDirection, EmotionEngine, EmotionSnapshot, EmotionState,
    EmotionalInertia, LongingParams, LongingState, ReunionBurst, classify_compound,
    detect_mixed_emotion,
};
use companion_core::PersonaId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::llm_appraisal::MAX_APPRAISAL_DELTA;
use crate::mapper::map_text_to_affect;
use crate::prompt::project_to_english_prose;

/// Errors emitted by emotion snapshot serialization or restoration.
#[derive(Debug, Error)]
pub enum EmotionError {
    /// Failed to serialize or deserialize an `EmotionSnapshot`.
    #[error("emotion snapshot JSON error: {0}")]
    SnapshotJson(#[from] serde_json::Error),
}

/// Read-only view of a persona's affective state for the GPUI Emotion Inspector.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmotionInspectorState {
    /// Owning persona ID.
    pub persona_id: PersonaId,
    /// Current `[pleasure, arousal, dominance]` values in `[-1.0, 1.0]`.
    pub pad: [f32; 3],
    /// Basic English emotion label (e.g. `"Joy"`, `"Calm"`).
    pub basic_label: String,
    /// Emoji glyph corresponding to `basic_label`.
    pub emoji: String,
    /// Compound English emotion label if matched (e.g. `"Gratitude"`).
    pub compound_label: Option<String>,
    /// True if positive/negative mixed affect is detected.
    pub is_mixed: bool,
    /// Current longing intensity (`0.0..=1.0`).
    pub longing_intensity: f32,
    /// Natural-language summary injected into system prompts.
    pub prompt_prose: String,
}

/// Report returned after applying an external affect stimulus.
#[derive(Debug, Clone, PartialEq)]
pub struct EmotionDeltaReport {
    /// Dominant English label after stimulus.
    pub dominant_emotion: String,
    /// Euclidean magnitude of the PAD change.
    pub delta_magnitude: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DirectionTag {
    SelfDirected,
    UserDirected,
    MemoryDirected,
    Neutral,
}

impl From<&EmotionDirection> for DirectionTag {
    fn from(dir: &EmotionDirection) -> Self {
        match dir {
            EmotionDirection::SelfDirected => Self::SelfDirected,
            EmotionDirection::UserDirected => Self::UserDirected,
            EmotionDirection::MemoryDirected => Self::MemoryDirected,
            EmotionDirection::Neutral => Self::Neutral,
        }
    }
}

impl From<DirectionTag> for EmotionDirection {
    fn from(tag: DirectionTag) -> Self {
        match tag {
            DirectionTag::SelfDirected => Self::SelfDirected,
            DirectionTag::UserDirected => Self::UserDirected,
            DirectionTag::MemoryDirected => Self::MemoryDirected,
            DirectionTag::Neutral => Self::Neutral,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SessionSnapshotV2 {
    version: u32,
    engine: EmotionSnapshot,
    last_direction: DirectionTag,
    has_memory_cue: bool,
}

/// Per-persona affective engine wrapping `atrium_emotion::EmotionEngine`.
pub struct PersonaEmotionSession {
    persona_id: PersonaId,
    engine: EmotionEngine,
    last_direction: EmotionDirection,
    has_memory_cue: bool,
    dirty: bool,
    dirty_seq: u64,
}

impl PersonaEmotionSession {
    /// Creates a new emotion session initialized from a persona's baseline PAD and decay rate.
    #[must_use]
    pub fn new(persona_id: PersonaId, baseline_pad: [f32; 3], decay_rate: f32) -> Self {
        let engine = build_engine(persona_id, baseline_pad, decay_rate);

        Self {
            persona_id,
            engine,
            last_direction: EmotionDirection::Neutral,
            has_memory_cue: false,
            dirty: false,
            dirty_seq: 0,
        }
    }

    /// Rebuilds the underlying engine with updated baseline PAD and decay rate while preserving live state.
    pub fn update_baseline_and_decay(&mut self, baseline_pad: [f32; 3], decay_rate: f32) {
        let snap = self.engine.snapshot();
        let mut rebuilt = build_engine(self.persona_id, baseline_pad, decay_rate);
        rebuilt.restore(&snap);
        self.engine = rebuilt;
        self.mark_dirty();
    }

    /// Restores engine state from a persisted snapshot JSON string (supports v2 envelope and legacy raw `EmotionSnapshot`).
    pub fn restore_from_json(&mut self, json: &str) -> Result<(), EmotionError> {
        if let Ok(v2) = serde_json::from_str::<SessionSnapshotV2>(json) {
            self.engine.restore(&v2.engine);
            self.last_direction = v2.last_direction.into();
            self.has_memory_cue = v2.has_memory_cue;
        } else {
            let snap: EmotionSnapshot = serde_json::from_str(json)?;
            self.engine.restore(&snap);
            self.last_direction = EmotionDirection::Neutral;
            self.has_memory_cue = false;
        }
        self.dirty = false;
        Ok(())
    }

    /// Serializes the full engine state, direction, and memory cue flag to JSON.
    pub fn snapshot_json(&self) -> Result<String, EmotionError> {
        let envelope = SessionSnapshotV2 {
            version: 2,
            engine: self.engine.snapshot(),
            last_direction: DirectionTag::from(&self.last_direction),
            has_memory_cue: self.has_memory_cue,
        };
        Ok(serde_json::to_string(&envelope)?)
    }

    /// Applies deterministic affect deltas extracted from a user message.
    pub fn apply_user_message(&mut self, text: &str) -> EmotionDeltaReport {
        let before = self.engine.current().pad();
        let mapped = map_text_to_affect(text);
        self.engine.affect(&mapped.delta);
        self.last_direction = mapped.direction;
        self.has_memory_cue = mapped.has_memory_cue;
        self.mark_dirty();
        self.finish_affect_report(before)
    }

    /// Applies a clamped external (e.g., post-turn LLM appraisal) affect delta and direction.
    pub fn apply_external_appraisal(
        &mut self,
        delta: EmotionState,
        direction: EmotionDirection,
        has_memory_cue: bool,
    ) -> EmotionDeltaReport {
        let before = self.engine.current().pad();
        let clamped_delta = EmotionState::new(
            sanitize_pad_axis(delta.pleasure).clamp(-MAX_APPRAISAL_DELTA, MAX_APPRAISAL_DELTA),
            sanitize_pad_axis(delta.arousal).clamp(-MAX_APPRAISAL_DELTA, MAX_APPRAISAL_DELTA),
            sanitize_pad_axis(delta.dominance).clamp(-MAX_APPRAISAL_DELTA, MAX_APPRAISAL_DELTA),
        );
        self.engine.affect(&clamped_delta);
        self.last_direction = direction;
        self.has_memory_cue = has_memory_cue;
        self.mark_dirty();
        self.finish_affect_report(before)
    }

    fn finish_affect_report(&self, before: [f32; 3]) -> EmotionDeltaReport {
        let current = self.engine.current();
        let after = current.pad();
        let mag = ((after[0] - before[0]).powi(2)
            + (after[1] - before[1]).powi(2)
            + (after[2] - before[2]).powi(2))
        .sqrt();
        let basic = self.engine.current_label();
        let ctx = CompoundContext {
            direction: self.last_direction.clone(),
            has_memory_cue: self.has_memory_cue,
            basic_label: basic.name,
        };
        let dominant_emotion = classify_compound(current, &ctx)
            .map_or_else(|| basic.en_name.to_owned(), |c| c.en_name.to_owned());
        EmotionDeltaReport {
            dominant_emotion,
            delta_magnitude: mag,
        }
    }

    /// Advances the autonomous affective loop (decay + OU drift + inertia + longing).
    pub fn tick(&mut self) -> EmotionInspectorState {
        self.engine.tick();
        self.mark_dirty();
        self.inspector_view()
    }

    /// Advances with an explicit hour (`0..24`), primarily for deterministic tests.
    pub fn tick_with_hour(&mut self, hour: u32) -> EmotionInspectorState {
        self.engine.tick_with_hour(hour);
        self.mark_dirty();
        self.inspector_view()
    }

    /// Returns natural-language English prose describing the persona's current mood.
    #[must_use]
    pub fn to_prompt_prose(&self) -> String {
        project_to_english_prose(
            &self.engine,
            self.last_direction.clone(),
            self.has_memory_cue,
        )
    }

    /// Returns true if state changed since the last [`Self::mark_clean`] call.
    #[must_use]
    pub const fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Returns the monotonic dirty mutation counter.
    #[must_use]
    pub const fn dirty_seq(&self) -> u64 {
        self.dirty_seq
    }

    /// Marks the session clean after persisting a snapshot.
    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    /// Marks the session clean only if `dirty_seq` still matches `expected_seq`.
    pub fn mark_clean_if_seq(&mut self, expected_seq: u64) {
        if self.dirty_seq == expected_seq {
            self.dirty = false;
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.dirty_seq = self.dirty_seq.saturating_add(1);
    }

    /// Produces a read-only [`EmotionInspectorState`] snapshot for GPUI rendering.
    #[must_use]
    pub fn inspector_view(&self) -> EmotionInspectorState {
        let current = self.engine.current();
        let basic = self.engine.current_label();
        let ctx = CompoundContext {
            direction: self.last_direction.clone(),
            has_memory_cue: self.has_memory_cue,
            basic_label: basic.name,
        };
        let compound_label = classify_compound(current, &ctx).map(|c| c.en_name.to_owned());
        let is_mixed = detect_mixed_emotion(current).is_some();
        let longing_intensity = self.engine.longing_state().map_or(0.0, |l| l.intensity);

        EmotionInspectorState {
            persona_id: self.persona_id,
            pad: current.pad(),
            basic_label: basic.en_name.to_owned(),
            emoji: basic.emoji.to_owned(),
            compound_label,
            is_mixed,
            longing_intensity,
            prompt_prose: self.to_prompt_prose(),
        }
    }
}

impl EmotionInspectorState {
    /// Returns the most specific active English emotion label.
    #[must_use]
    pub fn dominant_label(&self) -> String {
        self.compound_label
            .clone()
            .unwrap_or_else(|| self.basic_label.clone())
    }
}

fn build_engine(persona_id: PersonaId, baseline_pad: [f32; 3], decay_rate: f32) -> EmotionEngine {
    let seed = deterministic_seed(persona_id);
    let safe_pad = [
        sanitize_pad_axis(baseline_pad[0]),
        sanitize_pad_axis(baseline_pad[1]),
        sanitize_pad_axis(baseline_pad[2]),
    ];
    let safe_decay = if decay_rate.is_finite() {
        decay_rate.clamp(0.0, 1.0)
    } else {
        0.05
    };
    let default = EmotionState::from_pad(safe_pad);
    let drift = DriftParams {
        volatility: 0.012,
        mean_reversion: 0.02,
        baseline: [
            f64::from(safe_pad[0]),
            f64::from(safe_pad[1]),
            f64::from(safe_pad[2]),
        ],
    };
    EmotionEngine::new(default, safe_decay)
        .with_seed(seed)
        .with_drift(drift)
        .with_inertia(EmotionalInertia::default())
        .with_longing(LongingParams::default(), LongingState::default())
        .with_reunion_burst(ReunionBurst::default())
}

fn sanitize_pad_axis(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

fn deterministic_seed(id: PersonaId) -> u64 {
    let bytes = id.as_uuid().as_bytes();
    let mut acc = 0x517c_c1b7_2722_0a95_u64;
    for chunk in bytes.chunks(8) {
        let mut buf = [0_u8; 8];
        buf[..chunk.len()].copy_from_slice(chunk);
        acc ^= u64::from_le_bytes(buf);
        acc = acc.rotate_left(13).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_restore_is_bit_identical_across_ticks() {
        let pid = PersonaId::new();
        let mut s1 = PersonaEmotionSession::new(pid, [0.0, 0.0, 0.0], 0.05);
        s1.apply_user_message("Thank you for helping me solve this!");
        let snap_json = s1.snapshot_json().expect("serialize");

        s1.tick_with_hour(14);
        let pad_after = s1.inspector_view().pad;

        let mut s2 = PersonaEmotionSession::new(pid, [0.0, 0.0, 0.0], 0.05);
        s2.restore_from_json(&snap_json).expect("restore");
        s2.tick_with_hour(14);
        assert_eq!(s2.inspector_view().pad, pad_after);
    }

    #[test]
    fn finish_affect_report_matches_inspector_dominant_label() {
        let pid = PersonaId::new();
        let mut session = PersonaEmotionSession::new(pid, [0.0, 0.0, 0.0], 0.05);

        let r1 = session.apply_user_message("Thank you! I am grateful and happy you helped me!");
        assert_eq!(
            r1.dominant_emotion,
            session.inspector_view().dominant_label()
        );

        let r2 = session.apply_user_message("Remember back then when we fixed this crash?");
        assert_eq!(
            r2.dominant_emotion,
            session.inspector_view().dominant_label()
        );

        let r3 = session.apply_external_appraisal(
            EmotionState::new(-0.4, 0.4, -0.2),
            EmotionDirection::SelfDirected,
            false,
        );
        assert_eq!(
            r3.dominant_emotion,
            session.inspector_view().dominant_label()
        );
    }
}
