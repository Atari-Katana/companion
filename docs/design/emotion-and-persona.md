# Design Spec: `crates/emotion` & `crates/persona`

## 1. `crates/emotion` — Persona-Scoped Affective State (`atrium-emotion =0.4.0`)

### Responsibilities & Boundaries
- Wraps `atrium_emotion::EmotionEngine` strictly per persona.
- Zero GPU/neural model loading: conversational text/events map deterministically to PAD deltas (`EmotionState`) and `CompoundContext`.
- Advances autonomously via the 1-second `HeartbeatService` subscriber.

### Engine Construction & Capabilities
Each persona session constructs an `atrium_emotion::EmotionEngine` configured from the persona's baseline PAD + decay rate:
- `.with_drift(DriftParams)` — Ornstein-Uhlenbeck idle wobble around persona baseline.
- `.with_circadian(CircadianModulator::default())` — time-of-day arousal/pleasure modulation.
- `.with_inertia(EmotionalInertia::default())` — mood momentum & sensitivity scaling.
- `.with_longing(LongingParams, LongingState)` & `.with_reunion_burst(ReunionBurst::default())` — separation/reunion response when returning after downtime.

### Deterministic Text-to-Affect Mapper (`mapper.rs`)
- Pure-Rust, zero-LLM lexicon & punctuation/event analyzer (unit-tested independently):
  - Maps user turn sentiment, gratitude/praise, frustration/urgency, error events, task completions, and beacon alerts to bounded PAD deltas (`EmotionState`).
  - Infers `EmotionDirection` (`SelfDirected`, `UserDirected`, `MemoryDirected`, `Neutral`) via `atrium_emotion::infer_direction` + English keyword expansion.

### Natural-Language Prompt Injection (`prompt.rs`)
- Calls `atrium_emotion::classify_compound(engine.current(), &ctx)` and `atrium_emotion::detect_mixed_emotion(engine.current())` natively.
- Per ADR-005, projects `.en_name` (from `CompoundEmotion` or `EmotionLabel`) plus qualitative intensity (mild/moderate/strong) and direction into concise English prose (e.g., `"Current affective state: moderate Gratitude (warm, appreciative toward the user)."`), never dumping raw internal structs into the prompt.
- Emits `DomainEvent::EmotionUpdated` when dominant label or PAD delta exceeds threshold (feeding Attention Beacons `EmotionShift`).

### Snapshots
- `engine.snapshot() -> atrium_emotion::EmotionSnapshot` (includes full `ChaCha12Rng` state) is persisted to `emotion_snapshots` in SQLite on persona switch, periodic dirty-flush, and shutdown, and restored atomically via `engine.restore(&snap)`.

---

## 2. `crates/persona` — Versioned Personas & Atomic Switching

### Persona Schema (`model.rs`)
```rust
pub struct Persona {
    pub id: PersonaId,
    pub schema_version: u32, // current = 1
    pub name: String,
    pub system_prompt: String,
    pub portrait_path: Option<PathBuf>,
    pub voice_config: VoiceMetadata, // schema & UI editor only; NO TTS/STT engine
    pub baseline_pad: [f32; 3],
    pub decay_rate: f32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub struct VoiceMetadata {
    pub schema_version: u32,
    pub provider_label: String,
    pub voice_id: String,
    pub pitch_offset: f32,
    pub speaking_rate: f32,
    pub style_tags: Vec<String>,
    pub notes: String,
}
```

### Atomic Persona Switching (`switcher.rs`)
Guarded by an async `tokio::sync::Mutex<()>` switch lock:
1. Abort any active generation/stream for the outgoing persona and wait for cancellation settlement.
2. Snapshot & persist outgoing persona's `EmotionSnapshot` + active `conversation_id` in SQLite.
3. Load target persona record, restore target `EmotionEngine` from `emotion_snapshots`, bind `engram::Scope::user("dreadnought", target_id)`, load target persona's conversations, and filter Attention Beacons to `Global | Persona(target_id)`.
4. Commit new `ActivePersonaState` atomically and emit `DomainEvent::PersonaSwitched`.
5. Zero state bleed: outgoing conversation buffer, emotion engine, Engram scope, and persona beacons are completely replaced.

### Safeguarded Delete
Deleting the currently active or sole remaining persona is guarded: requires confirmation, prevents leaving zero personas (auto-creates/selects fallback if needed or blocks deleting the last persona), and cleans up scoped Engram vectors/facts via `Memory::delete_user_data`.
