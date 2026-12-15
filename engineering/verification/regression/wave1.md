# Wave 1 Independent Regression & Differential Verification (`ISS-001`..`ISS-009`)

- **Role:** Independent Verification Engineer (Sections 14 & 15)
- **Baseline Commit:** `8b60b5a` (`origin/main`) / `5671f67` (`HEAD` governance baseline)
- **Date (UTC):** `2026-12-15`
- **Proposals Audited:**
  - [wave1-storage-persona-emotion.md](file:///home/davidjackson/companion/engineering/proposals/wave1-storage-persona-emotion.md)
  - [wave1-core-hb-progress.md](file:///home/davidjackson/companion/engineering/proposals/wave1-core-hb-progress.md)
- **Verdict:** **PASS** (`8/8` `./scripts/verify.sh` gates green; `0` unintended/unknown behavioral deltas; `100%` contract compliance)

---

## 1. Targeted Wave 1 Test Execution (Exact Observed Outputs)

Command:
```bash
cargo test -p companion-storage --test repro_wave1_tests \
  -p companion-persona --test atomic_switch_tests \
  -p companion-emotion --test repro_emotion_tests \
  -p companion-core --test repro_config_tests \
  -p companion-heartbeat --test heartbeat_tests \
  -p companion-progress --test progress_tests \
  -p companion --test e2e_phase2_persona
```

Result (`EXIT:0`, duration `28s`):
- `companion` (`tests/e2e_phase2_persona.rs`): `1 passed; 0 failed` (`2.07s`)
  - `phase2_persona_switch_isolates_memory_emotion_and_persists_restart ... ok`
- `companion-core` (`tests/repro_config_tests.rs`): `1 passed; 0 failed` (`0.00s`)
  - `repro_iss006_load_or_default_bare_relative_path_in_cwd ... ok`
- `companion-emotion` (`tests/repro_emotion_tests.rs`): `5 passed; 0 failed` (`0.00s`)
  - `repro_iss004_30_ticks_do_not_saturate_pad_from_baseline ... ok`
  - `repro_iss004_snapshot_roundtrip_preserves_direction_and_memory_cue ... ok`
  - `repro_iss004_mapper_handles_unhappy_negation ... ok`
  - `repro_iss004_anger_prose_avoids_engaged_alert_energy ... ok`
  - `accept_iss004_contraction_negation_memory_cues_nan_and_legacy_snapshot ... ok`
- `companion-heartbeat` (`tests/heartbeat_tests.rs`): `4 passed; 0 failed` (`0.35s`)
  - `panic_timeout_and_overlap_are_isolated_from_healthy_subscribers ... ok`
  - `repro_iss007_1s_cadence_does_not_skip_ticks_on_jitter ... ok`
  - `repro_iss007_tick_seq_never_rewinds_on_slow_subscriber_completion ... ok`
  - `accept_iss007_shutdown_drains_tasks_child_token_cancels_and_late_register_keeps_seq ... ok`
- `companion-persona` (`tests/atomic_switch_tests.rs`): `7 passed; 0 failed` (`0.59s` standalone / `0.20s` in `verify.sh`)
  - `atomic_persona_switch_isolates_emotion_memory_and_survives_restart ... ok`
  - `repro_iss002_self_switch_does_not_deadlock_under_tick_contention ... ok`
  - `repro_iss003_select_conversation_rejects_cross_persona_ownership ... ok`
  - `repro_iss005_delete_persona_preserves_live_turns ... ok`
  - `repro_iss005_flush_failure_retains_dirty_flag ... ok`
  - `accept_iss005_corrupt_emotion_snapshot_falls_back_to_baseline ... ok`
  - `accept_iss005_update_persona_updates_active_baseline_without_losing_direction ... ok`
- `companion-progress` (`tests/progress_tests.rs`): `7 passed; 0 failed` (`0.28s`)
  - `fast_operation_never_shows_window_and_slow_operation_auto_closes ... ok`
  - `failure_closes_window_and_emits_exact_error ... ok`
  - `ui_cancel_triggers_operation_token ... ok`
  - `repro_iss008_cancel_respects_cancellable_false ... ok`
  - `repro_iss008_cancelled_op_fail_avoids_spurious_operation_failure ... ok`
  - `repro_iss008_overlapping_ops_keep_window_visible_without_drop ... ok`
  - `accept_iss008_hidden_and_cancelled_ops_emit_zero_monitor_wakeups ... ok`
- `companion-storage` (`tests/repro_wave1_tests.rs`): `8 passed; 0 failed` (`0.03s`)
  - `repro_iss001_upsert_task_preserves_reminders_deps_and_subtasks ... ok`
  - `repro_iss001_upsert_event_preserves_reminders ... ok`
  - `repro_iss001_upsert_routine_preserves_materializations ... ok`
  - `repro_iss001_upsert_task_rejects_invalid_and_self_dependencies ... ok`
  - `repro_iss003_insert_message_rejects_cross_persona_conversation ... ok`
  - `repro_iss009_verify_get_report_handles_empty_json ... ok`
  - `repro_iss009_library_mark_deferred_preserves_declined ... ok`
  - `accept_iss001_003_005_009_repository_edge_cases ... ok`

Total across Wave 1 targeted binaries: **33 passed, 0 failed**.

---

## 2. Full `./scripts/verify.sh` Verification (8/8 Gates)

Executed post-reverts and post-`ISS-005` amendment (`EXIT:0`, `24s`):
1. `[1/8] cargo fmt --all -- --check` — **PASSED**
2. `[2/8] cargo clippy --workspace --all-targets --all-features -- -D warnings` — **PASSED** (`0` warnings)
3. `[3/8] cargo test --workspace --lib` — **PASSED** (`17 passed; 0 failed` across 16 crates)
4. `[4/8] cargo test --workspace --tests` — **PASSED** (`80 passed; 0 failed`: 17 lib + 63 integration tests across all 16 crates, including `e2e_lifecycle`, `e2e_phase2_persona`, `e2e_phase3`..`e2e_phase6`, `agent_tests`, `beacons_tests`, `calendar_tests`, `contract_server`, `library_tests`, `memory_isolation_tests`, `persistence_tests`, `ui_tests`, `workbench_tests`, `cov_tests`, plus all 7 Wave 1 binaries)
5. `[5/8] RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps` — **PASSED**
6. `[6/8] File-size gate (<= 500 lines for .rs, .md, .toml, .sh)` — **PASSED**
7. `[7/8] Placeholder gate (zero stubs/TODO/FIXME in production code)` — **PASSED**
8. `[8/8] cargo build --workspace --all-targets` — **PASSED**

---

## 3. Differential Behavior Verification (`8b60b5a` vs. Wave 1 Working Tree)

| File / Symbol | Observable Behavior Delta | Classification | Issue ID |
|---|---|---|---|
| `crates/storage/src/repo_calendar.rs` (`insert_event_tx`, `insert_task_tx`, `upsert_routine`, `upsert_reminder`) | Switched `INSERT OR REPLACE` to `INSERT ... ON CONFLICT(id) DO UPDATE SET ...` (preserving `created_at`); avoids `ON DELETE CASCADE` / `ON DELETE SET NULL` child loss | `INTENDED` | `ISS-001` |
| `crates/storage/src/repo_calendar.rs` (`upsert_task`) | Rejects self-dependency (`InvalidOperation`), deduplicates `dependencies`, replaces `INSERT OR IGNORE` with `INSERT` so FK/CHECK errors surface | `INTENDED` | `ISS-001` |
| `crates/storage/src/repo_calendar.rs` (`delete_event`, `delete_task`) | Atomically clears counterpart `linked_event_id` / `linked_task_id` inside transaction before `DELETE` | `INTENDED` | `ISS-001` |
| `crates/storage/src/repo_chat.rs` (`insert_message`, `update_message_completion`) | Write-first `INSERT ... SELECT ... WHERE EXISTS (SELECT 1 FROM conversations WHERE id = ?2 AND persona_id = ?3)`; `UPDATE ... WHERE id = ?5 AND conversation_id = ?6`; returns `InvalidOperation` when `rows_affected() == 0` | `INTENDED` | `ISS-003` |
| `crates/storage/src/repo_persona.rs` (`delete_persona`) | Write-first `DELETE FROM personas WHERE id = ?1 AND (SELECT COUNT(*) FROM personas) > 1`; distinguishes sole-persona vs missing; deletes `persona_cursor_{id}` and `persona:{id}` beacons in same `tx` | `INTENDED` | `ISS-005` |
| `crates/storage/src/repo_verify.rs` (`get_report`) | Returns `Ok(None)` when `report_json.trim()` is empty or `"{}"` | `INTENDED` | `ISS-009` |
| `crates/storage/src/repo_library.rs` (`upsert_file`, `upsert_file_canonical`, `mark_deferred`, `mark_failed`) | Added `upsert_file_canonical` returning persisted canonical `LibraryFileId` in same `tx`; `mark_deferred` & `mark_failed` enforce `AND status != 'declined'` and check `rows_affected() == 0` | `INTENDED` | `ISS-009` |
| `crates/persona/src/manager.rs` (`switch_persona`, `switch_persona_locked`) | Self-switch returns `snapshot_from_session(&act)` directly under single `active.read()` without re-entering `active_snapshot()` | `INTENDED` | `ISS-002` |
| `crates/persona/src/manager.rs` (`update_persona`, `select_conversation`, `delete_persona`, `flush_active_emotion_if_dirty`, `load_session`) | `switch_lock` serializes `update_persona`, `select_conversation`, `delete_persona`, `flush_active_emotion_if_dirty`; `update_persona` sanitizes `baseline_pad`/`decay_rate` & updates live `ActiveSession` baseline; `select_conversation` enforces ownership; `delete_persona` reloads SQLite conversations/messages; `flush` clears dirty via `mark_clean_if_seq(seq)` only after `Ok`; `load_session` warns & resets corrupt JSON | `INTENDED` | `ISS-003`, `ISS-005` |
| `crates/app/src/commands.rs` (`handle_select_conversation`, `handle_delete_persona`) | `handle_select_conversation` mutates `ctx.active_conv_slot` only inside `Ok(updated)`; `handle_delete_persona` cancels `ctx.active_streams` when deleting the active persona (guarded by `was_active && can_delete` pre-delete and `was_active` on `Ok`) | `INTENDED` | `ISS-003`, `ISS-005` |
| `crates/emotion/src/session.rs` | Removes `CircadianModulator::default()`; sanitizes `baseline_pad` and `decay_rate` via `.is_finite()`; anchors `DriftParams` to `safe_pad`; adds `update_baseline_and_decay` (preserving snapshot, `last_direction`, `has_memory_cue` and marking dirty); adds `dirty_seq`/`mark_clean_if_seq`; emits `SessionSnapshotV2` while restoring both v2 and legacy raw `EmotionSnapshot` | `INTENDED` | `ISS-004`, `ISS-005` |
| `crates/emotion/src/mapper.rs` | Apostrophe-preserving tokenization + `NEGATION_WORDS` 2-token window + normalized multi-word `MEMORY_CUES` + added `"unhappy"`, `"upset"`, `"disappointed"`, `"failed"`, `"thanks"`, `"thankful"`, `"relaxed"` | `INTENDED` | `ISS-004` |
| `crates/emotion/src/prompt.rs` (`project_to_english_prose`) | Evaluates `pleasure < -0.35 && arousal > 0.45` and `pleasure < -0.35` before `arousal > 0.45` (Anger receives calming/empathetic guidance) | `INTENDED` | `ISS-004` |
| `crates/core/src/config.rs` (`AppConfig::save_to_path`) | Rejects empty `path` with `CoreError::InvalidConfig` and guards `!parent.as_os_str().is_empty()` before `create_dir_all` | `INTENDED` | `ISS-006` |
| `crates/heartbeat/src/scheduler.rs` | Integer `cadence_ticks`/`next_due_tick` scheduling; atomic `latest_tick_seq` + `send_if_modified` monotonic `diag.tick_seq`; `JoinSet` continuous reaping & 2s shutdown drain; per-run `child_token()` + `AbortOnDrop` | `INTENDED` | `ISS-007` |
| `crates/app/src/runtime.rs` (`AppRuntime`) | Stores `heartbeat_handle` and awaits it in `shutdown()` before `flush_active_emotion_if_dirty()` and `db.close()` (removed 50ms sleep) | `INTENDED` | `ISS-007` |
| `crates/progress/src/service.rs` | Co-locates `window_visible` inside `entries` Mutex (`entries -> recent_errors -> snap_tx`); `cancel()` honors `!cancellable` & keeps `Cancelled` entry until handle exits; `fail()` suppresses error for cancelled ops; `spawn_monitor` silent when hidden or only cancelled entries remain | `INTENDED` | `ISS-008` |

---

## 4. Contract Compliance Check

- **Permitted vs. Prohibited Files:** `git diff --name-only 8b60b5a -- crates/` contains only the exact source files authorized in both Wave 1 contracts plus additive/updated tests (`crates/app/tests/e2e_phase2_persona.rs`, `crates/core/tests/repro_config_tests.rs`, `crates/emotion/tests/repro_emotion_tests.rs`, `crates/heartbeat/tests/heartbeat_tests.rs`, `crates/persona/tests/atomic_switch_tests.rs`, `crates/progress/tests/progress_tests.rs`, `crates/storage/tests/repro_wave1_tests.rs`). Zero changes to migrations `001`..`005`, `Cargo.toml`, `crates/ui/**`, or Wave 2–4 subsystems.
- **File Size Limits (`<= 500` lines):** Verified via `wc -l` and Gate 6 — max modified source file is `crates/storage/src/repo_calendar.rs` at `454` lines (`crates/persona/src/manager.rs`: `419`, `crates/app/src/runtime.rs`: `418`, `crates/core/src/config.rs`: `411`, `crates/app/src/commands.rs`: `373`, `crates/heartbeat/src/scheduler.rs`: `361`, `crates/storage/src/repo_chat.rs`: `357`, `crates/emotion/src/session.rs`: `339`, `crates/progress/src/service.rs`: `329`, `crates/storage/src/repo_library.rs`: `295`, `crates/storage/src/repo_persona.rs`: `285`, `crates/emotion/src/mapper.rs`: `189`, `crates/storage/src/repo_verify.rs`: `137`, `crates/emotion/src/prompt.rs`: `94`).
- **API & Architecture:** Unidirectional 16-crate DAG, `#![deny(missing_docs)]`, `#![forbid(unsafe_code)]`, and all existing public signatures preserved.
