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
