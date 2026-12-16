# Architecture Decision Records (ADRs)

This document records significant architectural decisions, source discrepancies discovered during Phase 0 inspection, and rationale for choices made across `dreadnought-chat`.

---

## ADR-001: Pin Rust Toolchain to `1.99.1`

- **Status:** Accepted
- **Context:** Host system default `rustc` is `1.94.1`, while `1.99.1` is installed via `rustup`. `rig-core =0.47.2` and `rig-agent =0.47.2` specify `rust-version = "1.97.1"`, and `gpui =0.3.0` uses Rust Edition 2024.
- **Decision:** Pin `channel = "1.99.1"` with `components = ["rustfmt", "clippy"]` in `rust-toolchain.toml`.
- **Consequences:** Guarantees reproducible builds across all contributors and CI gates without toolchain drift.

## ADR-002: GPUI `0.2.2` Blade/Vulkan Rendering & Startup Telemetry

- **Status:** Accepted
- **Context:** `gpui = "=0.3.0"` pulls `gpui-macros = "=0.3.0"`, which calls unstable `str::trim_prefix` (`error[E0658]: use of unstable library feature 'trim_prefix_suffix'`) and fails on stable Rust `1.99.1`. Meanwhile `gpui = "=0.2.2"` compiles cleanly on stable `1.99.1`, bundles `Application::new()` directly (no separate `gpui_platform` crate needed), and renders on Linux via `blade_renderer` (Vulkan/Blade) over Wayland/X11.
- **Decision:** Pin `gpui = "=0.2.2"`. At startup, query `window.gpu_specs()` (`device_name`, `driver_name`, `driver_info`, `is_software_emulated`) and OS/display server identity (`wayland`/`x11`/`headless`), emitting structured `tracing::info!` diagnostics.
- **Consequences:** Full stable-toolchain compliance with hardware-accelerated Blade/Vulkan GUI rendering and zero compute/ML VRAM usage.

## ADR-003: Unified `sqlx = "=0.8.6"` SQLite Persistence Layer

- **Status:** Accepted
- **Context:** `jamjet-engram =0.5.0` depends on `sqlx = "0.8"` (`sqlite`, `runtime-tokio`, `uuid`, `chrono`, `json`). Mixing `rusqlite` (`libsqlite3-sys`) alongside `sqlx-sqlite` in the same workspace causes native SQLite symbol collisions or conflicting lock behavior on the same database file.
- **Decision:** Use `sqlx = "=0.8.6"` across `crates/storage` on a single SQLite database file (or isolated WAL pools) configured with `journal_mode = WAL`, `foreign_keys = ON`, `synchronous = NORMAL`, `busy_timeout = 5000`, and startup `PRAGMA integrity_check`.
- **Consequences:** Eliminates native linker conflicts, unifies async DB access on Tokio, and allows shared connection pooling/migration management.

## ADR-004: Custom `ScopedSqliteVectorStore` for `jamjet-engram`

- **Status:** Accepted
- **Context:** Direct inspection of `jamjet-engram-0.5.0/src/vector_embedded.rs` revealed three critical production gaps in `EmbeddedVectorStore`:
  1. `Memory::open()` creates an empty `EmbeddedVectorStore` and does **not** reload vectors from SQLite on restart.
  2. `EmbeddedVectorStore::search()` ignores `filter.scope` (commented as a no-op pass-through), relying only on post-fetch filtering in `Memory::recall`.
  3. `EmbeddedVectorStore::delete_by_scope()` calls `entries.clear()`, deleting vectors for **all** scopes/personas!
- **Decision:** Implement `ScopedSqliteVectorStore` in `crates/memory` implementing `engram::VectorStore`. Persist `(fact_id, persona_scope_key, embedding_blob, norm, metadata_json)` in a SQLite table `engram_vectors`, keep an in-memory per-persona partitioned index hydrated on startup, enforce scope isolation on every `search()`, and delete strictly `WHERE scope_key = ?` in `delete_by_scope()`. Wire it via `engram::Memory::new(fact_store, vector_store, graph_store, embedding)`.
- **Consequences:** Zero cross-persona vector leakage, full vector persistence across restarts, and safe per-persona deletion.

## ADR-005: `atrium-emotion 0.4.0` Native Helpers + English Prompt Projection

- **Status:** Accepted
- **Context:** Inspecting `atrium-emotion-0.4.0/src/{lib.rs,compound.rs}` showed that `to_natural_language()` formats using Chinese `.name` labels, whereas `EmotionLabel` and `CompoundEmotion` both carry `.en_name` (and `ReunionExpression` provides English/structured cues).
- **Decision:** Use `atrium_emotion::EmotionEngine` with `DriftParams`, `CircadianModulator`, `EmotionalInertia`, `LongingParams`/`LongingState`, and `ReunionBurst`, plus native `classify_compound`, `detect_mixed_emotion`, and `infer_direction`. Project `.en_name` + intensity + direction into natural-language English prompt context in `crates/emotion`.
- **Consequences:** Full fidelity with `atrium-emotion`'s PAD mathematics and compound taxonomy without awkward mixed-language system prompts.

## ADR-006: `rig-core =0.47.2` + `rig-agent =0.47.2` Split

- **Status:** Accepted
- **Context:** Inspecting `rig-core-0.47.2` showed `Agent`, `AgentBuilder`, `AgentRunner`, `AgentHook`, and `ToolServer` live in `rig-agent`, while `Tool`, `DynamicTool`, `ToolContext`, `Model`/`DynModel`, and OpenAI wires live in `rig-core`. `0.48.0-rc.2` is a release candidate.
- **Decision:** Pin both `rig-core = "=0.47.2"` and `rig-agent = "=0.47.2"`. Bind Rig's completion `Model` to Dreadnought via `crates/engine` so all chat, CoV, extraction, and agent calls share one HTTP client, auth header configuration, and base URL.
- **Consequences:** Stable release pinning and unified transport telemetry/cancellation.

## ADR-007: Client-Side Streaming Reasoning Parser (`<think>` + `reasoning_content`)

- **Status:** Accepted
- **Context:** Dreadnought `prompt_bridge.rs:122` currently sets `"enable_thinking": false` in Jinja rendering and emits `delta.content` only. Future Dreadnought versions or thinking-enabled model templates may emit `<think>...</think>` inline or `delta.reasoning_content` fields.
- **Decision:** `crates/engine` implements a deterministic streaming parser that classifies `delta.reasoning_content` and `<think>...</think>` spans into `StreamEvent::ReasoningDelta` and all outer text into `StreamEvent::ContentDelta`, holding partial `<think` / `</think` prefixes across chunk boundaries.
- **Consequences:** Guaranteed separation of thinking from final answers across both current and future Dreadnought builds.

## ADR-008: Workspace Topology & Unidirectional Crate DAG

- **Status:** Accepted
- **Decision:** Adopt the 16-crate workspace (`app`, `ui`, `core`, `engine`, `storage`, `heartbeat`, `progress`, `memory`, `context`, `verify`, `emotion`, `persona`, `library`, `calendar`, `agents`, `signals`) with strict layering `UI -> Services -> Domain -> Infrastructure` and `#![forbid(unsafe_code)]` + `#![deny(missing_docs)]` in every crate.
- **Consequences:** Clean compile boundaries, parallelizable testing, and zero circular dependencies.

## ADR-009: Embedding Source for `jamjet-engram` & Library Search

- **Status:** Accepted (User Approved Option A on 2026-12-13)
- **Context:** Dreadnought (`inference-serving` / `inference-launcher-core`) exposes **no** `/v1/embeddings` endpoint. `jamjet-engram` requires an `Arc<dyn engram::EmbeddingProvider>` for `Memory::add_fact`, `Memory::recall`, `HybridRetriever::search`, and `ConsolidationEngine::op_dedup`. The directive forbids loading any GPU/neural embedding model without explicit user permission.
- **Decision (Option A):** Implement a pure-Rust, zero-VRAM, CPU-only deterministic feature-hashed lexical/char-n-gram TF-IDF embedding provider (`DeterministicLexicalEmbedder`) implementing `engram::EmbeddingProvider`, paired with Engram's SQLite keyword search and graph traversal inside `HybridRetriever`.
- **Consequences:** Zero GPU memory footprint, zero external daemons, 100% deterministic offline operation, and cleanly swappable behind `engram::EmbeddingProvider` if Dreadnought exposes `/v1/embeddings` in the future.
