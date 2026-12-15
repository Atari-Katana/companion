# Wave 1 Pre-Fix Reproduction Log (`ISS-001`..`ISS-009`)

- **Baseline Commit:** `8b60b5a` (`main`, unmodified `crates/*/src/**`)
- **Toolchain:** `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1 (5f94df478 2026-08-27)`
- **Date (UTC):** `2026-12-15`

## Summary Matrix

| Issue | Test Binary | Pre-Fix Result |
|---|---|---|
| `ISS-001` | `companion-storage --test repro_wave1_tests` | 4 failed (`upsert_task`, `upsert_event`, `upsert_routine`, self-dep) |
| `ISS-002` | `companion-persona --test atomic_switch_tests` | 1 failed (2s deadlock timeout under `tick_active_emotion` contention) |
| `ISS-003` | `companion-storage` + `companion-persona` | 2 failed (`insert_message` & `select_conversation` cross-persona bleed) |
| `ISS-004` | `companion-emotion --test repro_emotion_tests` | 4 failed (PAD saturation, lost snapshot fields, `"unhappy"`, Anger prose) |
| `ISS-005` | `companion-persona --test atomic_switch_tests` | 2 failed (stale snapshot after turns, dirty flag cleared before DB write) |
| `ISS-006` | `companion-core --test repro_config_tests` | 1 passed on `rustc 1.99.1` (see note below) |
| `ISS-007` | `companion-heartbeat --test heartbeat_tests` | 2 failed (jitter tick skips `runs=10, tick_seq=12`; `tick_seq` rewind `6 -> 1`) |
| `ISS-008` | `companion-progress --test progress_tests` | 3 failed (`cancellable=false`, `"Operation"` error, `should_show_window` drop) |
| `ISS-009` | `companion-storage --test repro_wave1_tests` | 2 failed (`get_report` `'{}'` error; `mark_deferred` overwrites `Declined`) |

## Observed Command Runs & Exact Failing Outputs

### 1. `cargo test -p companion-storage --test repro_wave1_tests -- --nocapture` (`EXIT:101`)
`test result: FAILED. 0 passed; 7 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s`

- `repro_iss001_upsert_task_preserves_reminders_deps_and_subtasks` — **FAILED**:
  `panicked at crates/storage/tests/repro_wave1_tests.rs:60:5: upsert_task cascade-deleted task reminder`
- `repro_iss001_upsert_event_preserves_reminders` — **FAILED**:
  `panicked at crates/storage/tests/repro_wave1_tests.rs:112:5: upsert_event cascade-deleted event reminder`
- `repro_iss001_upsert_routine_preserves_materializations` — **FAILED**:
  `panicked at crates/storage/tests/repro_wave1_tests.rs:152:5: assertion left == right failed: upsert_routine cascade-deleted routine_materializations (left: 0, right: 1)`
- `repro_iss001_upsert_task_rejects_invalid_and_self_dependencies` — **FAILED**:
  `panicked at crates/storage/tests/repro_wave1_tests.rs:172:5: upsert_task silently swallowed self-dependency CHECK violation via INSERT OR IGNORE`
  *(Note: missing FK dependency alone returned SQLite `FOREIGN KEY constraint failed`; `INSERT OR IGNORE` swallowed the `CHECK (task_id != depends_on_task_id)` violation.)*
- `repro_iss003_insert_message_rejects_cross_persona_conversation` — **FAILED**:
  `panicked at crates/storage/tests/repro_wave1_tests.rs:208:5: insert_message allowed Persona B to write into Persona A's conversation`
- `repro_iss009_verify_get_report_handles_empty_json` — **FAILED**:
  `panicked at crates/storage/tests/repro_wave1_tests.rs:247:5: get_report must return Ok(None) for '{}' backfill row, got: Err(CorruptData { field: "message_verifications.report_json", details: "missing field `message_id` at line 1 column 2" })`
- `repro_iss009_library_mark_deferred_preserves_declined` — **FAILED**:
  `panicked at crates/storage/tests/repro_wave1_tests.rs:281:5: mark_deferred must not overwrite a permanently declined file (status=Deferred, res=Ok(()))`

### 2. `cargo test -p companion-persona --test atomic_switch_tests -- --nocapture` (`EXIT:101`)
`test result: FAILED. 1 passed; 4 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.03s` (existing `atomic_persona_switch_isolates_emotion_memory_and_survives_restart ... ok`)

- `repro_iss002_self_switch_does_not_deadlock_under_tick_contention` — **FAILED**:
  `panicked at crates/persona/tests/atomic_switch_tests.rs:151:5: switch_persona(active_id) deadlocked due to re-entrant RwLock::read() under writer contention`
- `repro_iss003_select_conversation_rejects_cross_persona_ownership` — **FAILED**:
  `panicked at crates/persona/tests/atomic_switch_tests.rs:181:5: select_conversation allowed Persona B to select Persona A's conversation`
- `repro_iss005_delete_persona_preserves_live_turns` — **FAILED**:
  `panicked at crates/persona/tests/atomic_switch_tests.rs:228:5: assertion left == right failed: delete_persona returned stale snapshot (0 messages) that would wipe live chat UI (left: 0, right: 1)`
- `repro_iss005_flush_failure_retains_dirty_flag` — **FAILED**:
  `panicked at crates/persona/tests/atomic_switch_tests.rs:249:5: dirty flag was cleared prematurely before DB write succeeded (second flush returned Ok(false))`

### 3. `cargo test -p companion-emotion --test repro_emotion_tests -- --nocapture` (`EXIT:101`)
`test result: FAILED. 0 passed; 4 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s`

- `repro_iss004_30_ticks_do_not_saturate_pad_from_baseline` — **FAILED**:
  `panicked at crates/emotion/tests/repro_emotion_tests.rs:16:5: 30 idle ticks saturated/drifted PAD far from baseline [0,0,0]: pad=[-0.48846662, -1.0, -0.19792119]`
- `repro_iss004_snapshot_roundtrip_preserves_direction_and_memory_cue` — **FAILED**:
  `panicked at crates/emotion/tests/repro_emotion_tests.rs:43:5: assertion left == right failed: last_direction lost across snapshot roundtrip`
  `left: "Current affective disposition: moderate Curiosity (Joy), balanced and situational. Keep tone natural, grounded, and attentive."`
  `right: "Current affective disposition: moderate Curiosity (Joy), oriented warmly/attentively toward the user. Keep tone natural, grounded, and attentive."`
- `repro_iss004_mapper_handles_unhappy_negation` — **FAILED**:
  `panicked at crates/emotion/tests/repro_emotion_tests.rs:66:5: "I am unhappy" must not yield positive pleasure, got 0.2`
- `repro_iss004_anger_prose_avoids_engaged_alert_energy` — **FAILED**:
  `panicked at crates/emotion/tests/repro_emotion_tests.rs:87:5: Anger prose must not advise 'engaged, alert energy': prose=Current affective disposition: moderate Anger, balanced and situational. Respond with engaged, alert energy.`

### 4. `cargo test -p companion-core --test repro_config_tests -- --nocapture` (`EXIT:0`)
`test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s`

- `repro_iss006_load_or_default_bare_relative_path_in_cwd` — **ok** on `rustc 1.99.1`:
  Direct `std::fs::create_dir_all("")` check on `rustc 1.99.1` returns `Ok(())` (older Rust stdlib returned `ENOENT`). `crates/core/src/config.rs:289` still lacks the explicit `!parent.as_os_str().is_empty()` guard present in `crates/storage/src/pool.rs:65` and will be explicitly hardened in Stage B.

### 5. `cargo test -p companion-heartbeat --test heartbeat_tests -- --nocapture` (`EXIT:101`)
`test result: FAILED. 1 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.35s` (existing `panic_timeout_and_overlap_are_isolated_from_healthy_subscribers ... ok`)

- `repro_iss007_1s_cadence_does_not_skip_ticks_on_jitter` — **FAILED**:
  `panicked at crates/heartbeat/tests/heartbeat_tests.rs:205:5: 1:1 cadence subscriber skipped ticks due to Instant jitter: runs=10, tick_seq=12`
- `repro_iss007_tick_seq_never_rewinds_on_slow_subscriber_completion` — **FAILED**:
  `panicked at crates/heartbeat/tests/heartbeat_tests.rs:225:13: tick_seq rewound backwards from 6 to 1 on slow subscriber completion`

### 6. `cargo test -p companion-progress --test progress_tests -- --nocapture` (`EXIT:101`)
`test result: FAILED. 3 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.14s` (existing 3 tests `ok`)

- `repro_iss008_cancel_respects_cancellable_false` — **FAILED**:
  `panicked at crates/progress/tests/progress_tests.rs:96:5: cancel() must return false for cancellable=false operation`
- `repro_iss008_cancelled_op_fail_avoids_spurious_operation_failure` — **FAILED**:
  `panicked at crates/progress/tests/progress_tests.rs:120:5: cancelled op must not record spurious failure in recent_errors: [OperationFailure { id: OperationId(...), label: "Operation", error: "cancelled by user", failed_at: ... }]`
- `repro_iss008_overlapping_ops_keep_window_visible_without_drop` — **FAILED**:
  `panicked at crates/progress/tests/progress_tests.rs:148:5: should_show_window dropped to false while overlapping op2 is still active`
