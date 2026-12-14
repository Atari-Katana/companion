# `dreadnought-chat` — Final Engineering Report

## 1. Executive Summary
`dreadnought-chat` is a commercial-grade, local-first, hardware-accelerated GPUI desktop conversational application written in 100% safe stable Rust (`1.99.1`) for the **Dreadnought** local inference engine (`Qwen3.5-9B-nvfp4`). Across Phases 0–7, all 16 workspace crates were implemented, integrated, benchmarked across 16 Criterion measurements, audited for concurrency/crash safety, and verified through all 8 gates of `./scripts/verify.sh`.

## 2. System Architecture & 16-Crate Topology
The workspace enforces strict unidirectional dependency flow (`UI -> Services -> Domain -> Infrastructure`, ADR-008):
- **Presentation (`crates/app`, `crates/ui`):** GPUI binary composition root and desktop UI (`ChatWorkspaceView`, `ProgressWindowView`, `beacons/`, `calendar/`, `tool_cards`, Markdown + 5-role typography).
- **Orchestration & Domain Services (`crates/engine`, `crates/agents`, `crates/beacons`, `crates/calendar`, `crates/verify`, `crates/context`, `crates/library`, `crates/persona`, `crates/memory`, `crates/heartbeat`, `crates/progress`):** Background Tokio services cleanly separated from GPUI rendering.
- **Infrastructure & Core (`crates/storage`, `crates/core`, `crates/emotion`):** SQLite WAL repositories + schema migrations (`001`–`005`), typed UUIDv4/UUIDv7 primitives, `EventBus`, and `atrium-emotion` PAD engine.
- Audited via `cargo tree --workspace --depth 2`: zero `gpui`, `sqlx`, or `reqwest` leaks into pure domain modules; zero circular dependencies.

## 3. Hardware Envelope & Strict GPU/VRAM Compliance
Target host: AMD Ryzen 9 5900X, 32 GB RAM, NVIDIA GeForce RTX 5060 Ti (16 GB VRAM), Linux.
- **Zero Extra ML Weights (ADR-009):** Confirmed `/home/davidjackson/dreadnought` exposes no `/v1/embeddings` route; implemented CPU-only `DeterministicLexicalEmbedder` (384-dim feature-hashed lexical/char-n-gram embeddings, zero VRAM consumption).
- **GPUI Hardware Acceleration:** `gpui =0.2.2` renders via Blade/Vulkan over Wayland/X11 and logs `window.gpu_specs()` + platform display info at startup.

## 4. Dependency Pinning & Toolchain Audit
- `rust-toolchain.toml` pins stable Rust **`1.99.1`** with `rustfmt` and `clippy` (ADR-001).
- Exact version pins (`=x.y.z`) enforced in `Cargo.toml` for `gpui =0.2.2` (ADR-002), `jamjet-engram =0.5.0`, `atrium-emotion =0.4.0`, `rig-core =0.47.2`, `rig-agent =0.47.2` (ADR-006), `sqlx =0.8.6` (ADR-003), `tokio =1.54.1`, `reqwest =0.12.28`, `rrule =0.14.0`, `chrono-tz =0.10.4`, `lopdf =0.47.0`, `pulldown-cmark =0.13.6`.
- `Cargo.lock` retains `libc = 0.2.189` compatibility required by `gpui =0.2.2`'s transitive `zed-async-tar` / `xattr` tree.

## 5. Streaming Engine & Dreadnought Contract Verification
`crates/engine` shares a single `reqwest::Client` pool (`DreadnoughtClient`) supporting `/health`, `/v1/models`, and `/v1/chat/completions` (sync JSON + SSE streaming):
- **Mid-stream cancellation:** Cancelling aborts both the UI consumer and HTTP/SSE future via `tokio_util::sync::CancellationToken`, preserving partial responses (`MessageStatus::Cancelled`).
- **Reasoning separation (ADR-007):** Streaming chunk state machine isolates `delta.reasoning_content` and split `<think>...</think>` blocks into `StreamEvent::ReasoningDelta` (`Reasoning / Thinking` collapsible UI card), never leaking internal reasoning into final answers.

## 6. Transactional SQLite WAL Persistence & Migrations
`crates/storage` (`sqlx =0.8.6`) runs `PRAGMA journal_mode = WAL`, `foreign_keys = ON`, `synchronous = NORMAL`, `busy_timeout`, and startup `PRAGMA integrity_check`:
- Five atomic migrations (`001_foundation` through `005_phase6_beacons`) manage conversations, messages, personas, emotion snapshots, `engram_vectors`, `library_files`, `message_verifications`, `calendar_events`/`tasks`/`task_dependencies`/`routines`/`reminders`, `tool_executions`, and `attention_beacons`/`beacon_events`/`beacon_rules`.

## 7. Typography, Progress & Heartbeat Subsystems
- **Typography (`crates/ui/src/typography/`):** 5 independent TOML-backed roles (`GeneralUi`, `ChatBody`, `Headings`, `Monospace`, `CodeBlocks`) with user `fonts/` live reload validated by `ttf-parser` before GPUI registration (corrupt files produce visible warnings without crashing).
- **Progress (`crates/progress`):** Centralized `ProgressService` + threshold-triggered (`500 ms`) `ProgressWindowView` with cancel tokens and error banners.
- **Heartbeat (`crates/heartbeat`):** Isolated 1s Tokio scheduler using `MissedTickBehavior::Skip`, panic/timeout isolation (`JoinHandle` / `tokio::time::timeout`), non-overlapping active guards, and 7 registered subscribers (`engine_health_probe`, `state_flush`, `emotion_tick`, `memory_consolidation`, `library_metadata_scan`, `calendar_processor`, `beacon_evaluator`).

## 8. Embedded Memory (`jamjet-engram`) & Persona Isolation
`crates/memory` embeds `jamjet-engram =0.5.0` via `ScopedSqliteVectorStore` (ADR-004):
- All facts, graph nodes, and 384-dim embeddings are strictly partitioned by `Scope::user("dreadnought", persona_id)`.
- Implements full 7-stage lifecycle (pre-turn recall -> context assembly -> budget enforcement -> response completion -> Dreadnought-backed extraction -> storage -> heartbeat consolidation).
- Verified cross-persona recall and deletion isolation in `memory_tests` and `e2e_phase2_persona`.

## 9. Affective State (`atrium-emotion`) & Atomic Persona Switching
`crates/emotion` and `crates/persona` enforce single-persona ownership of PAD state (`EmotionEngine`), natural-language English prose prompt projection (ADR-005), snapshots across ticks, versioned persona schemas (including voice metadata editor), and atomic switches (`SwitchPersona` cancels in-flight streams and swaps history, Engram scope, emotion state, and Attention Beacons with zero state bleed).

## 10. Personal Library, Persistence Classifier & Chain of Verification
- **Library (`crates/library`):** Heartbeat scans `~/library` metadata and gates hashing on 2-tick `mtime`/`size` stability; prompts UI (`Ingest Now` / `Defer` / `Decline`), persists permanent declines in SQLite (`WHERE status != 'declined'`), and ingests `.txt`/`.md`/`.pdf` (`lopdf`) with provenance tags.
- **Context (`crates/context`):** 7-category deterministic Tier-1 `PersistenceClassifier` + optional Dreadnought Tier-2 disambiguator + priority-budgeted `ContextAssembler` preserving recent turns.
- **Chain of Verification (`crates/verify`):** Opt-in 7-step blind CoV pipeline (`GenerateDraft -> PlanQuestions -> AnswerBlind -> CrossCheck -> ReviseDraft -> Complete`) isolating Step 1 drafts from independent evidence checks, exposing provenance inside collapsible `verify_panel.rs`.

## 11. Calendar, RFC 5545 Recurrence, Routines & Bidirectional Sync
`crates/calendar` implements `rrule =0.14.0` + `chrono-tz =0.10.4` DST spring-forward/fall-back resolution, task DAG cycle detection, idempotent routine catch-up (`(routine_id, occurrence_key)`), `[UPCOMING SCHEDULE]` prompt injection, transactional bidirectional `Event <-> Task` sync guarded by `SyncOrigin`, and GPUI Day/Week/Agenda/Tasks views (`calendar/`).

## 12. Rig Agent Runtime & 17 Permissioned Visible Tools
`crates/agents` bridges `rig-core`/`rig-agent =0.47.2` onto `DreadnoughtClient::reqwest_client()` via `DreadnoughtHttpTransport`:
- Opt-in `"Tools: ON"` header toggle runs bounded multi-turn tool execution (`max_tool_depth = 6`, `max_duration_secs = 120`, secret-redacting `TelemetryPermissionHook`), persisting and streaming live `ToolExecutionRecord` cards (`Running`/`Completed`/`Failed`/`Denied`, args, summary, exact error, duration).
- Registers 17 tools covering Memory (`2`), Library (`4`, strictly honoring permanent declines), Calendar/Routines (`3`), Tasks (`3`), and Attention Beacons (`5`).

## 13. Attention Beacons Subsystem
`crates/beacons` + `crates/ui/src/beacons/` deliver §4.14 completely:
- Typed `BeaconScope` (`Global` | `Persona(id)`), 10 `BeaconKind` variants, 5 severities (`Ambient`..`Critical`), pure finite-state machine + atomic SQLite `beacon_events` audit trail, deterministic bounded `SalienceScore`, `dedup_key` coalescing, per-kind cooldowns, automatic escalation/TTL expiration, Quiet Hours midnight wrap + Focus Mode, startup reconciliation, `[ACTIVE ATTENTION BEACONS]` injection, Beacon Rail + `Ctrl+Shift+B` Drawer (`All`/`Actionable+`/`Snoozed`/`History`, `Inspect`/`Ask Persona`/`Ack`/`15m`/`1h`/`4h`/`9AM`/`Resolve`/`Dismiss`), Urgent/Critical Toast, and Rules/Salience Inspector.

## 14. Concurrency, Lock Ordering, Cancellation & Crash-Recovery Audit
- `#![forbid(unsafe_code)]` and `#![deny(missing_docs)]` enforced workspace-wide.
- **Lock isolation:** Short-lived `std::sync::Mutex` guards (`active_streams`, `active_conv_slot`, `HookState`, custom rate limiter) are never held across `.await`; `LibraryService` serializes metadata scans against `defer`/`decline` via one `tokio::sync::Mutex<()>`; GPUI never calls `block_on`.
- **Bounded channels:** `UiCommand(128)`, `UiEvent(512)`, `EventBus(256)` prevent unbounded memory growth.
- **Crash recovery:** SQLite WAL + `PRAGMA integrity_check` + startup `reconcile_startup` + initial calendar `run_catchup_tick`.

## 15. Regression History
Two regressions caught during verification were root-cause fixed, locked with permanent tests, and logged in [regressions.md](file:///home/davidjackson/companion/docs/regressions.md):
- **REG-001:** Concurrent `LibraryScanner` vs `decline_file` race fixed with shared async mutex, pre-upsert status re-check, and SQLite `WHERE status != 'declined'`.
- **REG-002:** Initializing `tools_enabled = true` bypassed Phase 1 SSE streaming + mid-stream cancellation; fixed by aligning `"Tools: OFF"` opt-in toggle semantics with `"Verify: OFF"` while validating full E2E tool execution via explicit toggle.

## 16. Performance Benchmarks & Baseline Comparison
All 10 workspace Criterion suites ran cleanly (`--sample-size 20 --warm-up-time 1 --measurement-time 2`, recorded in [20261213-phase7.json](file:///home/davidjackson/companion/docs/benchmarks/20261213-phase7.json)):

| Benchmark | Phase Baseline | Phase 7 Measurement | Change | Status |
|---|---|---|---|---|
| `sqlite_wal_insert_message` | `78.906 us` | `82.154 us` | `+4.12%` | Stable |
| `sqlite_wal_list_messages` | `96.322 ms` | `95.095 ms` | `-1.27%` | Stable |
| `reasoning_stream_parser_turn` | `433.45 ns` | `450.67 ns` | `+3.97%` | Stable |
| `heartbeat_diagnostics_snapshot_read` | `128.31 ns` | `129.67 ns` | `+1.06%` | Stable |
| `emotion_tick` | `1.8816 us` | `1.8693 us` | `-0.65%` | Stable |
| `emotion_snapshot_serialize` | `26.604 us` | `26.778 us` | `+0.65%` | Stable |
| `engram_scoped_vector_recall_1k` | `723.75 us` | `742.87 us` | `+2.64%` | Stable |
| `library_metadata_scan_50_files` | `2.0863 ms` | `2.1543 ms` | `+3.26%` | Stable |
| `library_chunk_10k_chars` | `16.752 us` | `17.161 us` | `+2.44%` | Stable |
| `context_classify_turn` | `156.57 ns` | `172.53 ns` | `+10.19%` | Stable (<200 ns) |
| `context_assemble_40_turns` | `1.9708 us` | `1.8568 us` | `-5.78%` | Improved |
| `calendar_rrule_expand_30_days` | `6.2487 us` | `6.4641 us` | `+3.45%` | Stable |
| `calendar_format_upcoming_schedule` | `110.05 us` | `113.17 us` | `+2.84%` | Stable |
| `agents_sanitize_args_json` | `1.1534 us` | `1.2010 us` | `+4.13%` | Stable |
| `agents_tool_schema_generate` | `3.5122 us` | `3.4822 us` | `-0.85%` | Stable |
| `beacons_compute_salience` | `12.322 ns` | `11.603 ns` | `-5.84%` | Improved |

## 17. Automated Verification Matrix
- **`./scripts/verify.sh`:** All 8 gates passing (`fmt`, `clippy --all-targets --all-features -D warnings`, `--lib` unit tests, `--tests` integration/E2E/`#[gpui::test]` suites, `cargo doc --no-deps -D warnings`, `<= 500` line limit across all `.rs`/`.md`/`.toml`/`.sh` files, zero-placeholder check, `--all-targets` build).
- **`cargo run -p dreadnought-chat -- --smoke-headless`:** Passed (exit code `0`, migrations `001`–`005` applied, `heartbeat_tick=2`, clean `PRAGMA wal_checkpoint(TRUNCATE)`).
- **Live `DREADNOUGHT_URL` probe:** `${DREADNOUGHT_URL:-http://127.0.0.1:1234}/health` returned unreachable (`DREADNOUGHT_OFFLINE`) during Phase 7 smoke; HTTP/SSE streaming, cancellation, extraction, CoV, and Rig multi-turn tool calls are verified deterministically via in-process Axum contract servers.

## 18. Known Limitations & Operational Notes
- **Voice Metadata Scope:** Per §4.10, voice configuration exposes schema versioning and GPUI metadata editing without TTS/STT audio synthesis.
- **Embeddings:** `jamjet-engram` uses CPU `DeterministicLexicalEmbedder` per ADR-009 until/unless Dreadnought adds `/v1/embeddings`.
- **Live Server Availability:** End-to-end live inference against `Qwen3.5-9B-nvfp4` requires launching Dreadnought locally on port `1234` (or setting `DREADNOUGHT_URL`).

## 19. Release Readiness Assessment
**Ready for Production Desktop Use (with Live Dreadnought Server):** Zero compiler/clippy/rustdoc warnings, zero `unsafe` blocks, zero stubs/placeholders, maximum file length strictly `< 500` lines across all 16 crates, deterministic ACID SQLite persistence across restarts, strict per-persona isolation across memory/emotion/beacons, and full 8-gate `./scripts/verify.sh` compliance.
