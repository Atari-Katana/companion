# Phase 1 Baseline — Companion Chat Subsystem Remediation

- **Repository:** `/home/davidjackson/companion`
- **Branch & Remote Synchronization:** `main` == `origin/main` (clean working tree)
- **Baseline Commit SHA:** `012e9c6af8d3c250c8331c635e7333e818c26728`
- **Captured At:** `2026-12-16T00:35:00Z`

## 1. Host & Toolchain Environment
- **OS / Kernel:** `Linux 7.3.6-200.fc44.x86_64 x86_64`
- **CPU:** `AMD Ryzen 9 5900X 12-Core Processor` (24 logical CPUs)
- **Rust / Cargo:** `rustc 1.99.1 (58cf8f9c3 2026-10-13)` / `cargo 1.99.1 (5f94df478 2026-08-27)`
- **Build Constraint:** `CARGO_BUILD_JOBS=2` required for multi-crate builds/tests due to GNU `ld` concurrent GPUI link memory pressure.
- **Repository Guardrails (`scripts/verify.sh`):**
  1. `cargo fmt --all -- --check`
  2. `cargo clippy --workspace --all-targets --all-features -- -D warnings`
  3. `cargo test --workspace --lib`
  4. `cargo test --workspace --tests`
  5. `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps`
  6. Hard `<= 500` line ceiling across all `.rs`, `.md`, `.toml`, `.sh` files
  7. Zero `todo!()` / `unimplemented!()` / `TODO` / `FIXME` in `crates/*/src/**/*.rs`
  8. `cargo build --workspace --all-targets`

## 2. Workspace Architecture & Key Chat Subsystem Files
17 workspace crates (`edition = "2024"`, `#![forbid(unsafe_code)]`, `#![deny(missing_docs)]` on libraries):
- Core & Infrastructure: `companion-core`, `companion-autotune`, `companion-storage`, `companion-engine`
- Services: `companion-heartbeat`, `companion-progress`, `companion-emotion`, `companion-memory`, `companion-persona`, `companion-library`, `companion-context`, `companion-verify`, `companion-calendar`, `companion-agents`, `companion-beacons`
- UI & Application: `companion-ui` (decoupled from storage/services), `companion` (`crates/app`)

Key chat-subsystem source files and baseline line counts (`<= 500` ceiling):
| File | Lines | Headroom |
|---|---:|---:|
| `crates/app/src/commands.rs` | 497 | 3 |
| `crates/app/src/runtime.rs` | 497 | 3 |
| `crates/app/src/turn_runner.rs` | 493 | 7 |
| `crates/context/src/assembler.rs` | 491 | 9 |
| `crates/ui/src/chat/view.rs` | 490 | 10 |
| `crates/ui/src/chat/state.rs` | 489 | 11 |
| `crates/app/src/subscribers.rs` | 459 | 41 |
| `crates/persona/src/manager.rs` | 449 | 51 |
| `crates/ui/src/chat/stage.rs` | 426 | 74 |
| `crates/engine/src/client.rs` | 410 | 90 |
| `crates/storage/src/repo_chat.rs` | 410 | 90 |
| `crates/ui/src/bridge.rs` | 379 | 121 |
| `crates/app/src/verify_runner.rs` | 337 | 163 |
| `crates/app/src/emotion_appraisal.rs` | 299 | 201 |
| `crates/ui/src/chat/message_view.rs` | 295 | 205 |
| `crates/app/src/agent_runner.rs` | 293 | 207 |
| `crates/engine/src/sse.rs` | 262 | 238 |
| `crates/engine/src/reasoning_parser.rs` | 243 | 257 |
| `crates/app/src/settings_store.rs` | 188 | 312 |

## 3. Immutable Test Baseline (`012e9c6`)
- Command: `CARGO_BUILD_JOBS=2 cargo test --workspace --all-features --lib --tests`
- Duration: `28s`
- Result: **72 test targets, 239 passed, 0 failed, 1 ignored** (`live_chat_subsystem_soak_and_db_heal` requiring live external Dreadnought `inference-serve` on port 1337).
- Prior 8/8 `scripts/verify.sh` baseline confirmed clean at `012e9c6` (`engineering/reports/final-report.md` + prior commit history).

## 4. Immutable Criterion Benchmark Baseline (`012e9c6`)
Command: `CARGO_BUILD_JOBS=2 cargo bench -p companion-{context,engine,storage} --bench <name> -- --warm-up-time 1 --measurement-time 2`

| Benchmark | Mean / Point Estimate | 95% CI | Notes |
|---|---:|---:|---|
| `context_classify_turn` | `144.53 ns` | `[143.12, 146.18] ns` | Pure CPU heuristic classifier |
| `context_assemble_40_turns` | `7.3804 µs` | `[7.3670, 7.3964] µs` | 40-turn prompt assembly |
| `reasoning_stream_parser_turn` | `568.00 ns` | `[564.77, 571.89] ns` | Incremental `<think>` parser |
| `sqlite_wal_insert_message` | `87.086 µs` | `[86.331, 87.966] µs` | Transactional WAL insert + conv touch |
| `sqlite_wal_list_messages` | `101.99 ms` | `[101.12, 102.93] ms` | Full scan after 25k bench rows |

## 5. Known Measurement Limitations (Baseline)
- No live `inference-serve` instance is running on `:1337` at baseline capture; end-to-end latency/TTFT/TPS and concurrency stress metrics will be measured against deterministic Axum mock Dreadnought servers in Phase 10 alongside updated Criterion runs.
