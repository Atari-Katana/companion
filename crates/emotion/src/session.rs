//! Persona-scoped emotion engine lifecycle, heartbeat progression, and snapshot persistence.
//!
//! 1. Responsibility: Wraps `atrium_emotion::EmotionEngine` per persona with snapshot save/restore.
//! 2. Why it exists: Guarantees atomic isolation of emotional state across persona switches.
//! 3. Architectural boundaries: Service state wrapper; exposes inspector DTOs and prompt prose.
//! 4. Dependencies: `atrium-emotion`, `dreadnought-core`, `serde`, `serde_json`, `thiserror`.
//! 5. Relationships: Owned by `ActivePersonaSession` in `crates/persona`, updated by `heartbeat` and turns.

use atrium_emotion::{
    CircadianModulator, CompoundContext, DriftParams, EmotionDirection, EmotionEngine,
    EmotionSnapshot, EmotionState, EmotionalInertia, LongingParams, LongingState, ReunionBurst,
    classify_compound, detect_mixed_emotion,
};
use dreadnought_core::PersonaId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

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

/// Per-persona affective engine wrapping `atrium_emotion::EmotionEngine`.
pub struct PersonaEmotionSession {
    persona_id: PersonaId,
    engine: EmotionEngine,
    last_direction: EmotionDirection,
    has_memory_cue: bool,
    dirty: bool,
}

impl PersonaEmotionSession {
    /// Creates a new emotion session initialized from a persona's baseline PAD and decay rate.
    #[must_use]
    pub fn new(persona_id: PersonaId, baseline_pad: [f32; 3], decay_rate: f32) -> Self {
        let seed = deterministic_seed(persona_id);
        let default = EmotionState::from_pad(baseline_pad);
        let engine = EmotionEngine::new(default, decay_rate.clamp(0.0, 1.0))
            .with_seed(seed)
            .with_drift(DriftParams::new(0.012, 0.02))
            .with_circadian(CircadianModulator::default())
            .with_inertia(EmotionalInertia::default())
            .with_longing(LongingParams::default(), LongingState::default())
            .with_reunion_burst(ReunionBurst::default());

        Self {
            persona_id,
            engine,
            last_direction: EmotionDirection::Neutral,
            has_memory_cue: false,
            dirty: false,
        }
    }

    /// Restores engine state from a persisted [`EmotionSnapshot`] JSON string.
    pub fn restore_from_json(&mut self, json: &str) -> Result<(), EmotionError> {
        let snap: EmotionSnapshot = serde_json::from_str(json)?;
        self.engine.restore(&snap);
        self.dirty = false;
        Ok(())
    }

    /// Serializes the full engine state (including ChaCha12 RNG state) to JSON.
    pub fn snapshot_json(&self) -> Result<String, EmotionError> {
        let snap = self.engine.snapshot();
        Ok(serde_json::to_string(&snap)?)
    }

    /// Applies deterministic affect deltas extracted from a user message.
    pub fn apply_user_message(&mut self, text: &str) -> EmotionDeltaReport {
        let before = self.engine.current().pad();
        let mapped = map_text_to_affect(text);
        self.engine.affect(&mapped.delta);
        self.last_direction = mapped.direction;
        self.has_memory_cue = mapped.has_memory_cue;
        self.dirty = true;

        let after = self.engine.current().pad();
        let mag = ((after[0] - before[0]).powi(2)
            + (after[1] - before[1]).powi(2)
            + (after[2] - before[2]).powi(2))
        .sqrt();
        EmotionDeltaReport {
            dominant_emotion: self.inspector_view().dominant_label(),
            delta_magnitude: mag,
        }
    }

    /// Advances the autonomous affective loop (decay + OU drift + circadian + inertia + longing).
    pub fn tick(&mut self) -> EmotionInspectorState {
        self.engine.tick();
        self.dirty = true;
        self.inspector_view()
    }

    /// Advances with an explicit hour (`0..24`), primarily for deterministic tests.
    pub fn tick_with_hour(&mut self, hour: u32) -> EmotionInspectorState {
        self.engine.tick_with_hour(hour);
        self.dirty = true;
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

    /// Marks the session clean after persisting a snapshot.
    pub fn mark_clean(&mut self) {
        self.dirty = false;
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
}
