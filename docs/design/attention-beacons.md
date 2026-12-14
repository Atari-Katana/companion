# Design Spec: `crates/beacons` — Attention Beacons Subsystem

## 1. Purpose & Architectural Boundaries
`crates/beacons` is a proactive, salience-ranked, anti-fatigue cognitive and operational signaling engine. It bridges background events (calendar, tasks, routines, library, emotion, memory, verification, agents, engine health) with both **GPUI visual focus** and **persona conversational awareness** without popup spam.

- `crates/beacons` depends only on `core`, `storage`, `heartbeat`, and `emotion`.
- Zero `gpui`, `reqwest`, or `rig` dependencies inside `crates/beacons`.

## 2. Domain Model (`model.rs`)

- `BeaconId(Uuid)`: UUIDv7 (time-ordered).
- `BeaconScope`: `Global` | `Persona(PersonaId)`.
- `BeaconKind`:
  - `CalendarUpcoming { event_id: EventId, starts_at: DateTime<Utc> }`
  - `TaskOverdue { task_id: TaskId, due_at: DateTime<Utc> }`
  - `RoutineDue { routine_id: RoutineId, scheduled_for: DateTime<Utc> }`
  - `LibraryNewFiles { count: usize, paths_preview: Vec<String> }`
  - `EmotionShift { persona_id: PersonaId, dominant_emotion: String, delta_magnitude: f32 }`
  - `MemoryConsolidation { persona_id: PersonaId, merged_count: usize, status: String }`
  - `VerificationDiscrepancy { message_id: MessageId, discrepancy_count: usize }`
  - `AgentActionRequired { agent_name: String, run_id: String, reason: String }`
  - `EngineHealth { status: String, latency_ms: Option<u64>, error_summary: Option<String> }`
  - `Custom { category: String, metadata_json: serde_json::Value }`
- `BeaconSeverity`: `Ambient = 0`, `Advisory = 1`, `Actionable = 2`, `Urgent = 3`, `Critical = 4`.
- `BeaconState`:
  - `Active`
  - `Acknowledged { acknowledged_at: DateTime<Utc> }`
  - `Snoozed { until: DateTime<Utc> }`
  - `Resolved { resolved_at: DateTime<Utc>, resolution_note: Option<String> }`
  - `Dismissed { dismissed_at: DateTime<Utc> }`
  - `Expired { expired_at: DateTime<Utc> }`
- `SalienceScore(f32)`: Clamped strictly to `[0.0, 1.0]`.
- `SourceRef`: Typed UI navigation target (`ConversationMessage`, `CalendarEvent`, `Task`, `Routine`, `LibraryPanel`, `EmotionInspector`, `EngineSettings`, `None`).
- `Beacon`: `{ id, scope, kind, severity, state, salience, dedup_key, title (<=80 chars), summary (<=240 chars), source_ref, created_at, updated_at, expires_at, escalation_count, inject_into_context }`.

## 3. State Machine & Audit Invariants (`lifecycle.rs`)

Allowed transitions (enforced in pure domain `transition()` function; invalid transitions return `BeaconError::InvalidTransition`):
- `Active` -> `Acknowledged | Snoozed | Resolved | Dismissed | Expired`
- `Acknowledged` -> `Resolved | Dismissed | Active` (permitted **only** when `new_severity > current_severity`)
- `Snoozed` -> `Active` (auto-woken when `now >= until`) | `Resolved | Dismissed`
- `Resolved | Dismissed | Expired` -> **terminal** (no outbound transitions; a new beacon may be created only after cooldown expires and no active/acknowledged/snoozed row shares `dedup_key`).

Every transition atomically updates `attention_beacons` AND inserts an immutable row in `beacon_events` inside one SQLite transaction.

## 4. Salience Scoring Formula (`salience.rs`)

Deterministic pure function `compute_salience(input: &SalienceInput) -> SalienceScore`:
1. **Base Severity Weight:** `Ambient: 0.15`, `Advisory: 0.35`, `Actionable: 0.60`, `Urgent: 0.82`, `Critical: 0.96`.
2. **Time Urgency Curve:**
   - For deadline-bearing kinds (`CalendarUpcoming`, `TaskOverdue`, `RoutineDue`): smoothly adds up to `+0.18` as `starts_at - now` approaches 0 or overdue duration grows.
   - For non-deadline `Ambient`/`Advisory`: decays smoothly after age > 15m down to a floor of `0.05`.
3. **Interaction Affinity Dampening:** Based on historical dismiss ratio for that `BeaconKind`, applies a multiplier in `[0.75, 1.0]` **except** when `severity == Critical` (never dampened).
4. **Persona Emotional Modulation:** For `BeaconScope::Persona(id)`, optional bounded `±0.05` modulation based on current PAD arousal/pleasure; strictly zero effect on `Urgent`/`Critical`.
5. Final score clamped to `[0.0, 1.0]`.

## 5. Producers, Anti-Fatigue & Quiet Hours (`engine.rs`)

- **Ingestion Paths:**
  1. Event-driven `DomainEvent` listener (`EngineHealthChanged`, `VerificationCompleted`, `LibraryFilesDetected`, `EmotionUpdated`, `MemoryConsolidated`, `AgentActionRequired`).
  2. Heartbeat subscriber (`beacon_evaluator`, cadence 5s): wakes expired snoozes, auto-expires stale `Ambient`/`Advisory` beacons past `expires_at`, evaluates `CalendarUpcoming` escalation (`30m -> Advisory`, `10m -> Actionable`, `0m -> Urgent`), and checks `TaskOverdue` / `RoutineDue`.
- **Anti-Fatigue Controls:**
  - Unique `dedup_key` updates existing open beacon instead of creating duplicates.
  - Per-kind `cooldown_secs` prevents re-creating new beacons immediately after dismissal/resolution.
- **Quiet Hours & Focus Mode:**
  - Configurable daily window (`quiet_hours_start` .. `quiet_hours_end`, handling midnight wrap) + instant **Focus Mode** toggle.
  - During Quiet/Focus: `Ambient`, `Advisory`, `Actionable` are recorded silently in Drawer (no pulse, no toast). `Critical` always surfaces; `Urgent` is suppressed unless `quiet_hours_bypass == true` in `beacon_rules`.

## 6. SQLite Persistence & Startup Reconciliation (`crates/storage`)

- `attention_beacons`: Primary table + `INDEX idx_beacons_active ON attention_beacons(state_kind, scope_key, salience DESC)` + `UNIQUE INDEX idx_beacons_open_dedup ON attention_beacons(dedup_key) WHERE state_kind IN ('active', 'acknowledged', 'snoozed')`.
- `beacon_events (event_id, beacon_id, from_state, to_state, actor, reason, timestamp)`.
- `beacon_rules (kind_key PRIMARY KEY, enabled, min_severity, cooldown_secs, quiet_hours_bypass, inject_into_context)`.
- **Startup Reconciliation:** Expires past-TTL beacons, wakes overdue snoozes, and auto-resolves `TaskOverdue`/`CalendarUpcoming` beacons whose underlying task/event is already completed or deleted.

## 7. Context, Rig Tools & GPUI Surface

- **Context (`crates/context`):** Queries top-N (default 5) `Active` beacons matching `Global | Persona(active_id)` with `inject_into_context == true` and `salience >= threshold` -> formats compact `[ACTIVE ATTENTION BEACONS]` block. Switching personas immediately excludes the previous persona's beacons.
- **Rig Tools (`crates/agents`):** `beacons_list_active`, `beacons_acknowledge`, `beacons_snooze`, `beacons_resolve`, `beacons_create`.
- **GPUI (`crates/ui/src/beacons/`):**
  1. Persistent **Beacon Rail** in top chrome (count badge, max severity color/icon, Focus Mode indicator, subtle pulse on new `Actionable+` respecting `reduced_motion`).
  2. Keyboard-navigable **Beacon Drawer** (`Ctrl+Shift+B`) with tabs (`All`, `Actionable+`, `Snoozed`, `History`) and cards with `Inspect / Jump`, `Ask Persona`, `Acknowledge`, `Snooze` (15m / 1h / 4h / Tomorrow 9 AM), `Resolve`, `Dismiss`.
  3. **Transient Toast Surface** strictly for non-suppressed `Urgent` / `Critical` beacons.
  4. **Beacon Rules & Salience Inspector** settings panel.
