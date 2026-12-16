# Design Spec: `crates/signals` — Signals Subsystem

## 1. Purpose & Architectural Boundaries
`crates/signals` is a proactive, salience-ranked, anti-fatigue cognitive and operational signaling engine. It bridges background events (calendar, tasks, routines, library, emotion, memory, verification, agents, engine health) with both **GPUI visual focus** and **persona conversational awareness** without popup spam.

- `crates/signals` depends only on `core`, `storage`, `heartbeat`, and `emotion`.
- Zero `gpui`, `reqwest`, or `rig` dependencies inside `crates/signals`.

## 2. Domain Model (`model.rs`)

- `SignalId(Uuid)`: UUIDv7 (time-ordered).
- `SignalScope`: `Global` | `Persona(PersonaId)`.
- `SignalKind`:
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
- `SignalSeverity`: `Ambient = 0`, `Advisory = 1`, `Actionable = 2`, `Urgent = 3`, `Critical = 4`.
- `SignalState`:
  - `Active`
  - `Acknowledged { acknowledged_at: DateTime<Utc> }`
  - `Snoozed { until: DateTime<Utc> }`
  - `Resolved { resolved_at: DateTime<Utc>, resolution_note: Option<String> }`
  - `Dismissed { dismissed_at: DateTime<Utc> }`
  - `Expired { expired_at: DateTime<Utc> }`
- `SalienceScore(f32)`: Clamped strictly to `[0.0, 1.0]`.
- `SourceRef`: Typed UI navigation target (`ConversationMessage`, `CalendarEvent`, `Task`, `Routine`, `LibraryPanel`, `EmotionInspector`, `EngineSettings`, `None`).
- `Signal`: `{ id, scope, kind, severity, state, salience, dedup_key, title (<=80 chars), summary (<=240 chars), source_ref, created_at, updated_at, expires_at, escalation_count, inject_into_context }`.

## 3. State Machine & Audit Invariants (`lifecycle.rs`)

Allowed transitions (enforced in pure domain `transition()` function; invalid transitions return `SignalError::InvalidTransition`):
- `Active` -> `Acknowledged | Snoozed | Resolved | Dismissed | Expired`
- `Acknowledged` -> `Resolved | Dismissed | Active` (permitted **only** when `new_severity > current_severity`)
- `Snoozed` -> `Active` (auto-woken when `now >= until`) | `Resolved | Dismissed`
- `Resolved | Dismissed | Expired` -> **terminal** (no outbound transitions; a new signal may be created only after cooldown expires and no active/acknowledged/snoozed row shares `dedup_key`).

Every transition atomically updates `signals` AND inserts an immutable row in `signal_events` inside one SQLite transaction.

## 4. Salience Scoring Formula (`salience.rs`)

Deterministic pure function `compute_salience(input: &SalienceInput) -> SalienceScore`:
1. **Base Severity Weight:** `Ambient: 0.15`, `Advisory: 0.35`, `Actionable: 0.60`, `Urgent: 0.82`, `Critical: 0.96`.
2. **Time Urgency Curve:**
   - For deadline-bearing kinds (`CalendarUpcoming`, `TaskOverdue`, `RoutineDue`): smoothly adds up to `+0.18` as `starts_at - now` approaches 0 or overdue duration grows.
   - For non-deadline `Ambient`/`Advisory`: decays smoothly after age > 15m down to a floor of `0.05`.
3. **Interaction Affinity Dampening:** Based on historical dismiss ratio for that `SignalKind`, applies a multiplier in `[0.75, 1.0]` **except** when `severity == Critical` (never dampened).
4. **Persona Emotional Modulation:** For `SignalScope::Persona(id)`, optional bounded `±0.05` modulation based on current PAD arousal/pleasure; strictly zero effect on `Urgent`/`Critical`.
5. Final score clamped to `[0.0, 1.0]`.

## 5. Producers, Anti-Fatigue & Quiet Hours (`engine.rs`)

- **Ingestion Paths:**
  1. Event-driven `DomainEvent` listener (`EngineHealthChanged`, `VerificationCompleted`, `LibraryFilesDetected`, `EmotionUpdated`, `MemoryConsolidated`, `AgentActionRequired`).
  2. Heartbeat subscriber (`signal_evaluator`, cadence 5s): wakes expired snoozes, auto-expires stale `Ambient`/`Advisory` signals past `expires_at`, evaluates `CalendarUpcoming` escalation (`30m -> Advisory`, `10m -> Actionable`, `0m -> Urgent`), and checks `TaskOverdue` / `RoutineDue`.
- **Anti-Fatigue Controls:**
  - Unique `dedup_key` updates existing open signal instead of creating duplicates.
  - Per-kind `cooldown_secs` prevents re-creating new signals immediately after dismissal/resolution.
- **Quiet Hours & Focus Mode:**
  - Configurable daily window (`quiet_hours_start` .. `quiet_hours_end`, handling midnight wrap) + instant **Focus Mode** toggle.
  - During Quiet/Focus: `Ambient`, `Advisory`, `Actionable` are recorded silently in Drawer (no pulse, no toast). `Critical` always surfaces; `Urgent` is suppressed unless `quiet_hours_bypass == true` in `signal_rules`.

## 6. SQLite Persistence & Startup Reconciliation (`crates/storage`)

- `signals`: Primary table + `INDEX idx_signals_active ON signals(state_kind, scope_key, salience DESC)` + `UNIQUE INDEX idx_signals_open_dedup ON signals(dedup_key) WHERE state_kind IN ('active', 'acknowledged', 'snoozed')`.
- `signal_events (event_id, signal_id, from_state, to_state, actor, reason, timestamp)`.
- `signal_rules (kind_key PRIMARY KEY, enabled, min_severity, cooldown_secs, quiet_hours_bypass, inject_into_context)`.
- **Startup Reconciliation:** Expires past-TTL signals, wakes overdue snoozes, and auto-resolves `TaskOverdue`/`CalendarUpcoming` signals whose underlying task/event is already completed or deleted.

## 7. Context, Rig Tools & GPUI Surface

- **Context (`crates/context`):** Queries top-N (default 5) `Active` signals matching `Global | Persona(active_id)` with `inject_into_context == true` and `salience >= threshold` -> formats compact `[ACTIVE SIGNALS]` block. Switching personas immediately excludes the previous persona's signals.
- **Rig Tools (`crates/agents`):** `signals_list_active`, `signals_acknowledge`, `signals_snooze`, `signals_resolve`, `signals_create`.
- **GPUI (`crates/ui/src/signals/`):**
  1. Persistent **Signal Rail** in top chrome (count badge, max severity color/icon, Focus Mode indicator, subtle pulse on new `Actionable+` respecting `reduced_motion`).
  2. Keyboard-navigable **Signal Drawer** (`Ctrl+Shift+B`) with tabs (`All`, `Actionable+`, `Snoozed`, `History`) and cards with `Inspect / Jump`, `Ask Persona`, `Acknowledge`, `Snooze` (15m / 1h / 4h / Tomorrow 9 AM), `Resolve`, `Dismiss`.
  3. **Transient Toast Surface** strictly for non-suppressed `Urgent` / `Critical` signals.
  4. **Signal Rules & Salience Inspector** settings panel.
