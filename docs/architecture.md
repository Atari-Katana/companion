# `dreadnought-chat` System Architecture

## 1. Architectural Principles & Layering

`dreadnought-chat` enforces a strict unidirectional dependency DAG across 16 workspace crates:

`UI (app, ui)` -> `Services / Orchestration (engine, agents, context, verify, memory, persona, library, calendar, beacons, progress, heartbeat)` -> `Infrastructure (storage)` -> `Domain Core (core, emotion)`

Hard invariants across every crate:
- `#![deny(missing_docs)]` and `#![forbid(unsafe_code)]` in all 16 crates.
- Domain crates (`core`, `emotion`, `beacons`, `calendar`, `context`, `persona`) have **zero** dependencies on `gpui`, `sqlx`, or `reqwest`.
- `storage` never depends on `ui`, `engine`, or service crates; service crates either receive trait abstractions or call `storage` repositories cleanly.
- Every `.rs`, `.md`, `.toml`, and `.sh` file is strictly `<= 500` lines.

## 2. Crate Dependency Graph

```mermaid
flowchart TD
    app["crates/app (dreadnought-chat: bootstrap, composition root)"] --> ui["crates/ui (GPUI views, theme, fonts, beacons UI)"]
    app --> engine["crates/engine (Dreadnought HTTP/SSE, streaming)"]
    app --> storage["crates/storage (SQLite WAL pool, 5 migrations, repos)"]
    app --> heartbeat["crates/heartbeat (1s Tokio scheduler, diagnostics)"]
    app --> progress["crates/progress (ProgressService, thresholds)"]
    app --> agents["crates/agents (Rig agents, 17 tools, hook)"]
    app --> beacons["crates/beacons (Attention Beacons engine, salience)"]
    app --> calendar["crates/calendar (RFC 5545, routines, tasks, sync)"]
    app --> library["crates/library (~/library scanner, ingestion)"]
    app --> persona["crates/persona (schema, atomic switching)"]
    app --> memory["crates/memory (jamjet-engram, ScopedSqliteVectorStore)"]
    app --> emotion["crates/emotion (atrium-emotion wrapper)"]
    app --> context["crates/context (7-category classifier, prompt builder)"]
    app --> verify["crates/verify (7-step Chain of Verification)"]

    ui --> core["crates/core (IDs, errors, config, EventBus, domain models)"]
    ui --> progress
    ui --> heartbeat
    ui --> emotion

    agents --> engine
    agents --> memory
    agents --> library
    agents --> calendar
    agents --> beacons
    agents --> storage
    agents --> core

    verify --> engine
    verify --> library
    verify --> memory
    verify --> core

    context --> engine
    context --> memory
    context --> core

    beacons --> storage
    beacons --> core

    calendar --> storage
    calendar --> core

    library --> storage
    library --> memory
    library --> progress
    library --> core

    persona --> storage
    persona --> memory
    persona --> emotion
    persona --> core

    memory --> storage
    memory --> engine
    memory --> core

    engine --> core
    progress --> core
    heartbeat --> core
    emotion --> core
    storage --> core
```

## 3. Runtime & Thread Isolation Model

```
+---------------------------------------+       bounded tokio::sync::mpsc / watch       +---------------------------------------+
|          GPUI Main / Render Thread    | <===========================================> |   Dedicated Tokio Multi-Thread Pool   |
|  - Window event loop & wgpu/Vulkan    |                                               |  - HTTP/SSE streaming (reqwest)       |
|  - Typography / CosmicText shaping    |   Commands (SendTurn, Cancel, SwitchPersona)  |  - SQLite WAL pool (sqlx)             |
|  - Zero blocking I/O or SQLite calls  | --------------------------------------------> |  - 1s HeartbeatService scheduler      |
|  - Polls async rx via cx.spawn()      |                                               |  - Rig agent turns & CoV pipeline     |
|  - Renders UI, Progress, Beacons      | <-------------------------------------------- |  - jamjet-engram & library ingestion  |
+---------------------------------------+   UiEvents (StreamDelta, Progress, Beacons)   +---------------------------------------+
```

- The GPUI main thread NEVER runs `block_on` on network/DB I/O or performs synchronous SQLite queries.
- `crates/app` starts a dedicated multi-threaded Tokio runtime (`tokio::runtime::Builder::new_multi_thread().enable_all()`) and bridges events to GPUI via `async_channel` / `tokio::sync::mpsc` consumed inside GPUI `cx.spawn(...)` tasks.

## 4. State Ownership Matrix

| State Domain | Owning Crate | SQLite Persistence (`crates/storage`) | In-Memory Runtime State | Isolation Boundary |
|---|---|---|---|---|
| App Config & Typography | `core` / `ui` | `app_settings` + `config.toml` | `AppConfig`, `FontRegistry` | Global |
| Conversations & Messages | `storage` / `ui` | `conversations`, `messages`, `message_verifications`, `tool_executions` | Active view buffer | Strictly `persona_id` |
| Active Persona & Profiles | `persona` | `personas`, `app_state(active_persona_id)` | `ActivePersonaSession` (atomic `ArcSwap`/RwLock) | Per `persona_id` |
| Affective State (PAD) | `emotion` | `emotion_snapshots` | `atrium_emotion::EmotionEngine` per active session | Strictly `persona_id` |
| Long-Term Memory | `memory` | Engram tables (`facts`, `graph_*`, `engram_vectors`) | `engram::Memory` + partitioned cosine index | Strictly `Scope::user("dreadnought", persona_id)` |
| Personal Library | `library` | `library_files` (includes `declined_at`) | Metadata scan cache (mtime/size stability) | Global index; facts tagged with provenance |
| Calendar, Tasks, Routines | `calendar` | `calendar_events`, `tasks`, `task_dependencies`, `routines`, `reminders` | 5-min evaluation cursor | Global (filtered into context) |
| Attention Beacons | `beacons` | `attention_beacons`, `beacon_events`, `beacon_rules` | Cooldown & quiet-hours evaluator | `Global` or `Persona(persona_id)` |
| Long-Running Progress | `progress` | Ephemeral (in-memory only) | `ProgressRegistry` (`OperationId` map + cancel tokens) | Global |
| Heartbeat Telemetry | `heartbeat` | Ephemeral (in-memory only) | `HeartbeatSnapshot` (`watch::Sender`) | Global |

## 5. Lifecycle: Startup, Atomic Persona Switch & Shutdown

1. **Bootstrap (`crates/app`):** Parse `config.toml` + env overrides (`DREADNOUGHT_URL`), initialize `tracing`, ensure `~/library` exists, open SQLite WAL pool, run `PRAGMA integrity_check` and versioned migrations, reconcile `attention_beacons` against DB state, restore active persona + emotion snapshot + last conversation, start Tokio runtime + `HeartbeatService`, launch GPUI window, log `window.gpu_specs()` and `PlatformInfo`.
2. **Atomic Persona Switch (`crates/persona`):** Acquire switch lock -> persist outgoing persona's `EmotionSnapshot` + conversation cursor -> clear UI active stream (aborting any in-flight generation first) -> load target persona record, conversation list, Engram `Scope`, restored `EmotionEngine`, voice metadata, and persona-filtered `AttentionBeacons` -> commit swap in one state transition -> emit `AppEvent::PersonaSwitched`. Zero state bleed.
3. **Graceful Shutdown:** Cancel active turns & progress tokens -> stop `HeartbeatService` (awaiting in-flight subscribers up to 2s) -> flush active `EmotionSnapshot` and window/UI state to SQLite -> close SQLite pool cleanly.
