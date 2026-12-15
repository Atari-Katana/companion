# Wave 3 Independent Regression & Differential Verification (`ISS-020`..`ISS-025`)

- **Role:** Independent Verification Engineer (Sections 14 & 15)
- **Baseline Commit:** `79be630` (`main`, post-Wave 2)
- **Date (UTC):** `2026-12-15`
- **Proposal Audited:** [wave3-calendar-beacons-app.md](file:///home/davidjackson/companion/engineering/proposals/wave3-calendar-beacons-app.md)
- **Verdict:** **PASS** (`8/8` `./scripts/verify.sh` gates green; `0` unintended/unknown behavioral deltas; `100%` §16 contract compliance)

---

## 1. Targeted Wave 3 Test Execution (Exact Observed Outputs)

Commands:
```bash
cargo test -p companion-calendar -p companion-beacons -p companion-storage -p companion-core
cargo test -p companion --test repro_wave3_app --test acceptance_wave3_app --test e2e_phase4_calendar --test e2e_phase6_beacons
```

Observed Results (`EXIT:0`):
- `companion-calendar`:
  - `lib`: `0 passed; 0 failed`
  - `tests/calendar_tests.rs`: `3 passed; 0 failed` (`0.02s`)
  - `tests/repro_wave3_calendar.rs`: `5 passed; 0 failed` (`0.02s`) — `repro_iss020_{rrule_subsecond_truncation_misses_first_occurrence,list_events_in_window_includes_in_progress_recurring_event,add_task_dependency_rejects_nonexistent_with_not_found,run_catchup_tick_handles_backward_clock_skew,update_event_status_scheduled_noop_preserves_in_progress_task}`
- `companion-beacons`:
  - `lib`: `0 passed; 0 failed`
  - `tests/acceptance_wave3_beacons.rs`: `4 passed; 0 failed` (`0.02s`) — `accept_{active_escalation_writes_audit_event,snoozed_escalation_wakes_only_on_critical,task_id_reminder_dedup_isolates_same_timestamp_tasks,evaluate_tick_skips_noop_writes_and_refreshes_salience_decay}`
  - `tests/beacons_tests.rs`: `3 passed; 0 failed` (`0.02s`)
  - `tests/repro_wave3_beacons.rs`: `8 passed; 0 failed` (`0.04s`) — 6 `repro_iss021_*` + 2 `repro_iss022_*`
- `companion-core`:
  - `lib`: `6 passed; 0 failed` (`0.00s`) — includes `beacons::tests::salience_clamps_and_scope_isolates_accurately`
  - `tests/repro_config_tests.rs`: `1 passed; 0 failed` (`0.00s`)
- `companion-storage`:
  - `lib`: `0 passed; 0 failed`
  - `tests/acceptance_wave3_storage.rs`: `2 passed; 0 failed` (`0.02s`) — `accept_{malformed_scope_key_returns_corrupt_data,migration_005_to_006_upgrade_partitions_open_dedup_by_scope}`
  - `tests/persistence_tests.rs`: `4 passed; 0 failed` (`0.03s`)
  - `tests/repro_wave1_tests.rs`: `8 passed; 0 failed` (`0.04s`)
- `companion` (`crates/app`):
  - `tests/repro_wave3_app.rs`: `3 passed; 0 failed` (`0.09s`) — `repro_iss023_startup_unfired_due_reminder_creates_beacon`, `repro_iss024_settings_persist_across_app_runtime_restart`, `repro_iss025_new_conversation_auto_renames_on_first_message_and_updates_ui`
  - `tests/acceptance_wave3_app.rs`: `2 passed; 0 failed` (`0.06s`) — `accept_{general_conversation_auto_renames_and_updates_ui,event_bus_lagged_reconciles_missed_beacons}`
  - `tests/e2e_phase4_calendar.rs`: `1 passed; 0 failed` (`0.06s`)
  - `tests/e2e_phase6_beacons.rs`: `1 passed; 0 failed` (`0.16s`)

Total across targeted Wave 3 binaries: **51 passed; 0 failed** (including **24/24** new Wave 3 repro & acceptance tests vs. **0/16** pre-fix repro passes against `79be630`).

---

## 2. Full `./scripts/verify.sh` Verification (8/8 Gates, Post-Revert & Post-Report)

1. `[1/8] cargo fmt --all -- --check` — **PASSED**
2. `[2/8] cargo clippy --workspace --all-targets --all-features -- -D warnings` — **PASSED** (`0` warnings)
3. `[3/8] cargo test --workspace --lib` — **PASSED** (`18 passed; 0 failed` across 16 crates)
4. `[4/8] cargo test --workspace --tests` — **PASSED** (`153 passed; 0 failed` across 53 test binaries: 18 lib + 135 integration tests)
5. `[5/8] RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps` — **PASSED**
6. `[6/8] File-size gate (<= 500 lines for .rs, .md, .toml, .sh)` — **PASSED**
7. `[7/8] Placeholder gate (zero stubs/TODO/FIXME in production code)` — **PASSED**
8. `[8/8] cargo build --workspace --all-targets` — **PASSED**

---

## 3. Differential Behavior Verification (`79be630` vs. Current Working Tree)

| File / Symbol | Observable Behavior Delta | Classification | Issue ID |
|---|---|---|---|
| [recurrence.rs](file:///home/davidjackson/companion/crates/calendar/src/recurrence.rs) | Adds `trunc_subsecs` (`with_nanosecond(0)`); truncates `dtstart_utc` in `validate_rrule` and `dtstart_utc`/`window_start` (`eff_start = trunc_subsecs(window_start).min(window_end)`) in `expand_rrule_occurrences` after preserving `window_end >= window_start` validation | `INTENDED` | `ISS-020` |
| [service.rs](file:///home/davidjackson/companion/crates/calendar/src/service.rs) | `list_events_in_window` expands recurring events from `search_start = (window_start - dur).max(ev.starts_at)` (clamped `dur >= 0`) and filters `ends_at >= window_start && starts_at <= window_end`; `add_task_dependency` verifies both `task_id` and `depends_on` exist (`CalendarError::NotFound`) prior to cycle check | `INTENDED` | `ISS-020` |
| [catchup.rs](file:///home/davidjackson/companion/crates/calendar/src/catchup.rs), [sync.rs](file:///home/davidjackson/companion/crates/calendar/src/sync.rs) | `run_catchup_tick` clamps `bounded_start = last_processed.min(now).max(now - 30d)`; `update_event_status` syncs linked task only when `task_to_event_status(t.status) != new_status` | `INTENDED` | `ISS-020` |
| [beacons.rs](file:///home/davidjackson/companion/crates/core/src/beacons.rs) | `BeaconScope::from_scope_key` returns `Option<Self>`: `"global" => Some(Global)`, `"persona:<uuid>" => Some(Persona(id))`, malformed => `None` (fails closed) | `INTENDED` | `ISS-022` |
| [006_beacon_scope_isolation.sql](file:///home/davidjackson/companion/crates/storage/migrations/006_beacon_scope_isolation.sql), [pool.rs](file:///home/davidjackson/companion/crates/storage/src/pool.rs) | Registers migration 6 rebuilding `idx_beacons_open_dedup` over `(scope_key, dedup_key) WHERE state_kind IN ('active', 'acknowledged', 'snoozed')` | `INTENDED` | `ISS-022` |
| [repo_beacons.rs](file:///home/davidjackson/companion/crates/storage/src/repo_beacons.rs), [repo_beacons_codec.rs](file:///home/davidjackson/companion/crates/storage/src/repo_beacons_codec.rs) | `decode_beacon_row` maps invalid `scope_key` to `StorageError::CorruptData`; `transition_beacon_tx` persists `kind_key`, `kind_json`, `inject_into_context`; `list_for_scope(None, ...)` restricts to `scope_key = 'global'`; adds `find_open_by_scope_and_dedup_key`, `last_terminal_for_scope_and_kind`, `latest_terminal_for_scope_and_dedup` while keeping legacy methods intact | `INTENDED` | `ISS-022` |
| [Cargo.toml](file:///home/davidjackson/companion/crates/beacons/Cargo.toml), [engine.rs](file:///home/davidjackson/companion/crates/beacons/src/engine.rs), [salience.rs](file:///home/davidjackson/companion/crates/beacons/src/salience.rs) | Adds `chrono-tz` & `rrule` workspace deps; adds `serialize_quiet_config`/`deserialize_quiet_config` & `emit_or_update_at`; skips no-op SQLite updates when unchanged (salience diff `< 0.01`); audits `Active`/`Acknowledged`/`Snoozed` escalations; suppresses re-emit of dismissed `TaskOverdue`/`CalendarUpcoming`/`RoutineDue` instances and scopes cooldowns by `(scope, dedup_key)` or `(scope, kind_key)` | `INTENDED` | `ISS-021` |
| [lifecycle.rs](file:///home/davidjackson/companion/crates/beacons/src/lifecycle.rs), [evaluator.rs](file:///home/davidjackson/companion/crates/beacons/src/evaluator.rs), [producers.rs](file:///home/davidjackson/companion/crates/beacons/src/producers.rs) | `TransitionAction::Expire` allows `Snoozed`; `TransitionAction::Escalate` on `Snoozed` wakes to `Active` only for `Critical` (sub-critical preserves `Snoozed`); `resolve_stale_target` runs in `reconcile_startup` & `evaluate_tick`; TTL expiry precedes `WakeFromSnooze`; `evaluate_tick` refreshes salience decay, expands recurring `ev.rrule` (`occ_end > now`, `warn!`+`continue` on invalid RRULE), increments `changed_count` on any `changed` regardless of `should_toast`; `EngineHealthChanged(Healthy)` resolves open health beacon returning `Ok(Some(...))`; `CalendarReminderDue` includes `task_id` in `dedup_key` | `INTENDED` | `ISS-021` |
| [runtime.rs](file:///home/davidjackson/companion/crates/app/src/runtime.rs), [commands.rs](file:///home/davidjackson/companion/crates/app/src/commands.rs), [commands_beacons.rs](file:///home/davidjackson/companion/crates/app/src/commands_beacons.rs), [turn_runner.rs](file:///home/davidjackson/companion/crates/app/src/turn_runner.rs), [settings_store.rs](file:///home/davidjackson/companion/crates/app/src/settings_store.rs) | Restores `QuietHoursConfig`, `verify_enabled`, and `tools_enabled` from `app_state` before initial `UiEvent`s and persists toggles on command; spawns `spawn_beacon_event_listener` before `calendar.run_catchup_tick`; `RecvError::Lagged` runs `evaluate_tick` + `emit_beacons_state`; auto-renames `"General"` & `"New Chat"` (trimmed `<= 36` chars), syncs `PersonaManager`, emits `UiEvent::Hydrated` + reports/tools | `INTENDED` | `ISS-023`, `ISS-024`, `ISS-025` |

`UNINTENDED`: **0** | `UNKNOWN`: **0**.

---

## 4. §16 Contract Compliance Check

- **Permitted vs. Prohibited Paths:** `git diff 79be630 -- crates/ui crates/storage/src/repo_calendar.rs crates/persona crates/emotion crates/heartbeat crates/progress crates/engine crates/agents crates/verify crates/memory crates/context crates/library Cargo.toml docs/architecture.md` is completely empty (`PROHIBITED_DIFF_EMPTY`). Root `Cargo.toml` and `docs/architecture.md` are untouched; `crates/beacons/Cargo.toml` added only workspace dependencies `chrono-tz` and `rrule`.
- **Preserved Interfaces:** `CalendarService` public methods, `BeaconService::{emit_or_update, transition, list_for_persona}`, `EmitOutcome` public fields, `BeaconRepository::{find_open_by_dedup_key, last_terminal_timestamp}`, `UiCommand`/`UiEvent`, and `AppRuntime::{start, shutdown}` remain backward-compatible.
- **Reviewer Guardrails:** Sub-critical `Snoozed` escalations keep `Snoozed`; `evaluator.rs` filters `ends_at > now`, warns+continues on invalid RRULE, and checks expiry before `WakeFromSnooze`; `maybe_auto_rename_conversation` re-emits reports/tools after `UiEvent::Hydrated`; `runtime.rs` emits restored `VerificationSettingChanged`/`ToolsSettingChanged`; `EngineHealthChanged(Healthy)` returns `Ok(Some(...))` when resolving an open beacon.
- **File Size Limits (`<= 500` lines):** Verified via Gate 6 and `wc -l`; largest Wave 3 files are `crates/beacons/tests/repro_wave3_beacons.rs` (`481` lines), `crates/beacons/src/engine.rs` (`480` lines), `crates/app/src/turn_runner.rs` (`475` lines), `crates/storage/src/repo_beacons.rs` (`433` lines), `crates/app/src/runtime.rs` (`431` lines), and `crates/beacons/src/evaluator.rs` (`426` lines).
