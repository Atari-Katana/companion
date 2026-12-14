//! Versioned persona schema and voice metadata models.
//!
//! 1. Responsibility: Defines `PersonaRecord` and `VoiceMetadata` (schema/metadata only, no TTS/STT).
//! 2. Why it exists: Gives `storage`, `persona`, `emotion`, and `ui` a shared strongly typed contract.
//! 3. Architectural boundaries: Pure domain value types; no database or UI dependencies.
//! 4. Dependencies: `chrono`, `serde`, `std::path::PathBuf`, `crate::ids::PersonaId`.
//! 5. Relationships: Persisted by `PersonaRepository` and managed by `crates/persona`.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::PersonaId;

/// Versioned voice configuration metadata (schema and UI editor only; no audio synthesis).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceMetadata {
    /// Schema version for forward-compatible migrations.
    pub schema_version: u32,
    /// Optional TTS provider label (e.g. `"none"`, `"kokoro"`, `"piper"`).
    pub provider_label: String,
    /// Voice identifier within the provider.
    pub voice_id: String,
    /// Pitch offset in semitones (`-12.0..=12.0`).
    pub pitch_offset: f32,
    /// Speaking rate multiplier (`0.5..=2.0`).
    pub speaking_rate: f32,
    /// Descriptive style tags (e.g. `["warm", "measured"]`).
    pub style_tags: Vec<String>,
    /// Freeform voice direction notes.
    pub notes: String,
}

impl Default for VoiceMetadata {
    fn default() -> Self {
        Self {
            schema_version: 1,
            provider_label: "none".to_owned(),
            voice_id: String::new(),
            pitch_offset: 0.0,
            speaking_rate: 1.0,
            style_tags: Vec::new(),
            notes: String::new(),
        }
    }
}

/// Versioned persona profile persisted in SQLite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersonaRecord {
    /// Unique persona identifier.
    pub id: PersonaId,
    /// Persona record schema version (current = `1`).
    pub schema_version: u32,
    /// Display name.
    pub name: String,
    /// System prompt injected at the top of turns for this persona.
    pub system_prompt: String,
    /// Optional local portrait image path.
    pub portrait_path: Option<PathBuf>,
    /// Versioned voice metadata configuration.
    pub voice_config: VoiceMetadata,
    /// Baseline `[pleasure, arousal, dominance]` coordinates in `[-1.0, 1.0]`.
    pub baseline_pad: [f32; 3],
    /// Decay rate toward baseline per tick (`0.0..=1.0`).
    pub decay_rate: f32,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Last modification timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}
