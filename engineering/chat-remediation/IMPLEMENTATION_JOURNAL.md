# Implementation Journal — Chat System Architectural Remediation

- **Started:** `2026-12-16`
- **Baseline Commit:** `012e9c6af8d3c250c8331c635e7333e818c26728`

---

## Entry 001 — Phase 1 Baseline & Phase 8 Dual Review Completed
- Verified clean working tree synchronized with `origin/main` at `012e9c6`.
- Captured full workspace test baseline: `72` test targets, `239 passed; 0 failed; 1 ignored` (`CARGO_BUILD_JOBS=2 cargo test --workspace --all-features --lib --tests`, `28s`).
- Captured Criterion baselines for `context_classify_turn` (`144.53 ns`), `context_assemble_40_turns` (`7.3804 µs`), `reasoning_stream_parser_turn` (`568.00 ns`), `sqlite_wal_insert_message` (`87.086 µs`), `sqlite_wal_list_messages` (`101.99 ms`).
- Conducted independent Phase 8 dual reviews:
  - Review A (`18e0b0a0`, Senior Rust Architect): Conditional Approval + 7 architectural requirements (`shutdown` drain, `TurnFinalizer` `Drop` + DB Result check, `affect_epoch` tick immunity, `recently_terminal` commutative hydration, bounded SSE cancel select, file-size splits).
  - Review B (`4e984545`, Adversarial Programming Bug Reviewer): Identified 14 concrete deadlocks/races (`event_tx` drain deadlock, opaque FIFO supersede bug, self-reaping TOCTOU, `ConversationsUpdated` `active_conversation` corruption, agent raw-history bypass, partial-tool cancel UI staleness, CoV `recall_for_turn`/`emit_stage` cancel gaps, `StateFlushSubscriber` delete race, pre-affect prose).
- Created `engineering/chat-remediation/` documentation scaffolding under strict `<= 500` line limits.

## Entry 002 — Step 2: Canonical History & Context Assembly (`C-02`, `C-11`)
- **Pre-fix Reproduction (`crates/context/tests/chat_history_contract_tests.rs`):**
  - `repro_c02_assistant_legitimate_role_words_and_unclosed_think_not_truncated` FAILED on pre-fix code: `sanitize_assistant_history` truncated content at `\nuser\n` down to `"Here is an example ChatML transcript:"`.
  - `repro_c11_huge_system_prompt_never_omits_latest_user_message` FAILED on pre-fix code: Priority 1 huge system prompt consumed `total_budget`, leaving only `[system]` and omitting `"CRITICAL_LATEST_USER_QUERY"`.
- **Implemented:**
  - Created `crates/context/src/history.rs` (`CanonicalRole`, `CanonicalMessage`, `HistoryPolicy`, `normalize_historical_assistant_content`, `neutralize_control_tokens`, `to_wire_history_message`, `drop_orphaned_leading_assistants`, `build_prior_history_messages`).
  - Updated `crates/context/src/assembler.rs` to reserve minimum latest-user-turn budget, neutralize control tokens across all roles at the wire boundary only, strip orphaned leading `assistant` turns, and keep line count `<= 500`.
  - Added `to_rig_history_from_prompt` in `crates/agents/src/runner.rs` for Step 6 agent/CoV context unification.
- **Verified:** All unit & integration tests in `companion-context` (21/21 across `lib` + 4 test suites) and `companion-agents` (14/14), plus clippy and `cargo doc` with `-D warnings`, passed.

## Entry 003 — Step 3: SSE Transport Cancellation, Backpressure & Buffer Cap (`C-06`, `C-15`)
- **Pre-fix Reproduction (`crates/engine/tests/chat_transport_tests.rs`):**
  - `repro_c15_cancel_delivers_stream_event_cancelled_even_when_channel_is_full` FAILED pre-fix (`cancelled SSE stream under full-channel backpressure MUST deliver StreamEvent::Cancelled rather than silently closing tx`).
  - `c15_oversized_newline_less_sse_line_errors_without_oom` FAILED pre-fix (`Elapsed(())` — unbounded `sse_buf` accumulation without erroring).
- **Implemented (`crates/engine/src/sse.rs`):**
  - Added `send_cancellable`, cancellation-aware `process_sse_line` / `handle_sse_json` / `flush_parser` / `emit_segment`, loop-level `cancel.is_cancelled()` check, reliable bounded `StreamEvent::Cancelled` delivery, and a 4 MiB maximum SSE line cap.
- **Verified:** `companion-engine` (17/17 tests across lib, `chat_transport_tests`, `contract_server`, `repro_wave2_engine`), clippy, and `cargo doc` passed with `-D warnings`.

## Entry 004 — Step 4: Persona Affect Epoch & Scoped Appraisals (`C-04`)
- **Implemented:**
  - Extracted emotion methods from `crates/persona/src/manager.rs` (now 372 lines) into `crates/persona/src/manager_emotion.rs` (165 lines).
  - Added monotonic `affect_epoch: u64` on `ActiveSession`, incrementing strictly on persona transitions and conversational affect updates (NEVER on 1Hz `tick_active_emotion`).
  - Added `active_affect_epoch`, `apply_user_affect_for_persona`, and `apply_external_appraisal_for_persona` while preserving delegating compatibility wrappers.
- **Verified (`crates/persona/tests/emotion_epoch_tests.rs`):** All 8 `companion-persona` tests (7 `atomic_switch_tests` + `c04_epoch_rejects_stale_appraisal_after_switch_or_newer_turn_but_allows_ticks`), clippy, and `cargo doc` passed with `-D warnings`.

## Entry 005 — Step 5: `TurnId`, Scoped `UiEvent`s & Commutative `ChatStreamState` (`C-05`, `C-13`, `C-14` UI side)
- **Implemented:**
  - Added UUIDv7 `TurnId` in `crates/core/src/ids.rs` & re-exported in `crates/core/src/lib.rs`.
  - Extended `UiEvent` (`crates/ui/src/bridge.rs`) with `TurnStarted` and `conversation_id`/`turn_id`/authoritative `final_content`/`final_reasoning` payloads, plus `persona_id` on `ConversationsUpdated`.
  - Created `crates/ui/src/chat/stream_state.rs` (440 lines) and `crates/ui/src/chat/accessors.rs` (308 lines), making `Hydrated` + terminal events commutative via `recently_terminal`, buffering background stream deltas/tools/verify stages across thread switches, deduplicating `MessageAdded`, clearing `verify_stages` on all terminal events, isolating background `StreamError` banners, and preventing `ConversationsUpdated` from flipping `active_conversation`.
- **Verified (`crates/ui/tests/chat_stream_ownership_tests.rs`):** `companion-core` (11/11), `companion-ui` (36/36 including `c05_switch_threads_mid_stream...` & `c05_stale_hydrated_after_finished...`), and workspace `cargo check --all-targets` passed with zero warnings.

## Entry 006 — Step 6: Canonical Turn Coordinator, Affine `TurnFinalizer`, Unified Runners & Shutdown Drain (`C-01`, `C-03`, `C-04`, `C-12`, `C-13`, `C-14`, `C-15`)
- **Implemented:**
  - Created `crates/app/src/turn_lifecycle.rs` (affine `#[must_use] TurnFinalizer` with `Drop` fallback, cancel precedence, checked DB `update_message_completion`, uniform telemetry, and bounded 500ms terminal UI delivery).
  - Created `crates/app/src/turn_coordinator.rs` (`ConversationCoordinator` with `Mutex<LaneState> + Notify`, `superseded` burst preservation, stop-cancels-pending, per-conversation `bg_tasks`, global `preempt_background_on_send` GPU protection, and 3s-bounded `cancel_and_drain_{conversation,persona,all}`).
  - Split `crates/app/src/commands_conv.rs` and `crates/app/src/runtime_init.rs` to keep every file well under 500 lines (`commands.rs` 291, `commands_conv.rs` 222, `runtime.rs` 449, `turn_runner.rs` 481).
  - Unified `turn_runner.rs`, `agent_runner.rs`, and `verify_runner.rs` onto `TurnFinalizer`, post-affect `emotion_view.prompt_prose`, canonical budgeted prior history (`to_rig_history_from_prompt`), cancel-aware tool/stage forwarders, and partial-tool UI refresh on cancel.
  - Hardened `crates/verify/src/pipeline.rs` (`recall_for_turn` + `emit_stage` cancel-select + Step 7 check), `emotion_appraisal.rs` (`affect_epoch` + recovery-cancel handling), `settings_store.rs` (`ConversationsUpdated` auto-rename), `subscribers.rs` (removed racy `active_conversation_id` write), and `runtime.rs` (`shutdown` drains command loop & lanes before `db.close()`).
- **Verified:** All workspace `--all-features --lib --tests` suites passed cleanly (0 failures) and `companion` + `companion-verify` clippy `-D warnings` clean.

## Entry 007 — Step 7: Deterministic 16-Scenario E2E & Repeated Concurrency Suites (`C-01`, `C-03`, `C-04`, `C-06`..`C-10`, `C-12`, `C-15`)
- **Added:**
  - `crates/app/tests/chat_mock_support/mod.rs` (264 lines): shared deterministic Axum mock-Dreadnought server (`turn1_transcript`, `long_stream`, `slow_replace_base`, `eof_now`, `engine_503`, `agent_slow_cancel`, `cov_ok`/`cov_slow`, wire request capture, delayed external affect appraisal).
  - `crates/app/tests/chat_remediation_e2e.rs` (339 lines): Scenarios 1–5, 8–14, `C-06` (reasoning separation, `\nuser\n` preservation, `<|im_start|>` neutralization on `messages` while keeping `stop`, mid-stream cancel & replacement, agent + CoV completion & cancel, unexpected EOF, HTTP 503, DB restart hydration, stale persona affect epoch rejection). Fixed a test-side `MutexGuard` held across `.await` on `captured_wire` during authoring verification.
  - `crates/app/tests/chat_remediation_concurrency.rs` (375 lines): Scenarios 6, 7, 15, 16 (`persistence_failure_or_deleted_conv_never_emits_stream_finished`, parallel independent conversations A/B, rapid 3-message `M1`/`M2`/`M3` burst on A with thread switch to B, repeated 3-iteration stress).
- **Verified:**
  - `chat_remediation_e2e` 2/2 passed (0.99s); `chat_remediation_concurrency` 2/2 passed (3.58s initial + 5/5 repeat runs at `3.56s`, `3.54s`, `3.53s`, `3.55s`, `3.57s`); `clippy -p companion --tests --all-features -- -D warnings` 0 warnings.

## Entry 008 — Phases 10–11: Performance Benchmarks & Full Workspace Verification
- **Phase 10 Benchmarks:**
  - Criterion (`--warm-up-time 1 --measurement-time 2`): `context_classify_turn` `132.15 ns` (`-7.92%`), `context_assemble_40_turns` `2.6110 µs` (`-64.79%`), `reasoning_stream_parser_turn` `544.12 ns` (`-3.62%`), `sqlite_wal_insert_message` `88.302 µs` (`+1.04%`, `p=0.33`), `sqlite_wal_list_messages` `99.315 ms` (`-2.63%`).
  - Deterministic mock-Dreadnought harness (`crates/app/tests/chat_remediation_bench.rs`, 268 lines, `#[ignore]`): `mean_ttft_ms=4.202`, `mean_e2e_ms=48.131`, `mean_fin_ms=0.454`, `effective_tok_s=1329.7`, `mean_cancel_ms=0.315`, `parallel_4conv_ms=55.048`, `VmRSS 16588->171928 KiB`, `num_alive_tasks 7->17`.
- **Phase 11 Full Workspace Verification:**
  - `cargo fmt --all -- --check`: PASS.
  - `CARGO_BUILD_JOBS=2 cargo clippy --workspace --all-targets --all-features -- -D warnings`: PASS.
  - `CARGO_BUILD_JOBS=2 cargo test --workspace --all-features`: PASS (`96` targets, `252` passed, `0` failed, `2` ignored).
  - `CARGO_BUILD_JOBS=2 ./scripts/verify.sh`: PASS (`ALL 8 VERIFICATION GATES PASSED`, 3m25s).
