# Wave 5 Pre-Fix Reproduction Evidence (`ISS-032`..`ISS-034`)

- **Target Commit:** `94c7931` (`main` prior to Wave 5 fixes)
- **Date (UTC):** 2026-12-15

## `ISS-032` — Unchecked `chrono::Duration` / `DateTime` Panic Surface (4/4 Pre-Fix Fail)

1. `cargo test -p companion-beacons --test repro_wave5_panics` (`BEACONS_EXIT=101`, `0 passed; 2 failed`):
   - `repro_iss032_create_custom_huge_expiry_does_not_panic` panicked at `chrono-0.4.46/src/lib.rs:730:17: TimeDelta::minutes out of bounds` (triggered via `BeaconService::create_custom(..., Some(i64::MAX), ...)` at `crates/beacons/src/engine.rs:379`).
   - `repro_iss032_evaluate_tick_extreme_now_does_not_panic` panicked at `crates/beacons/src/evaluator.rs:398:19: 'DateTime + TimeDelta' overflowed` (triggered via `evaluate_tick(DateTime::<Utc>::MAX_UTC, None)`).
2. `cargo test -p companion-calendar --test repro_wave5_panics` (`CALENDAR_EXIT=101`, `0 passed; 2 failed`):
   - `repro_iss032_list_events_in_window_extreme_bounds_does_not_panic` panicked at `crates/calendar/src/service.rs:158:36: 'DateTime - TimeDelta' overflowed` (`list_events_in_window(DateTime::<Utc>::MIN_UTC, DateTime::<Utc>::MAX_UTC)`).
   - `repro_iss032_routine_and_horizon_extreme_durations_do_not_panic` panicked at `chrono-0.4.46/src/lib.rs:730:17: TimeDelta::minutes out of bounds` (`create_routine(duration_minutes: i64::MAX)` -> `run_catchup_tick`).

## `ISS-033` — GPUI `RefCell` Re-entrancy Hazard & Duplicate Lock Work

- Source inspection (`crates/app/src/gui.rs:99-128`): `let mut slot = progress_win.borrow_mut();` stays borrowed across `existing.update(...)`, `cx.open_window(...)`, and `handle.update(cx, |_, window, _| window.remove_window())` while `cx.on_window_closed` (`gui.rs:86`) calls `progress_win_close.borrow_mut()`, creating a synchronous `BorrowMutError` panic hazard if GPUI fires `on_window_closed` inline.
- Source inspection (`crates/persona/src/manager.rs:364-365`): `snapshot_from_session` computes `session.emotion.to_prompt_prose()` once directly and a second time inside `session.emotion.inspector_view()` (`crates/emotion/src/session.rs:255`) while holding `PersonaManager::active`.

## `ISS-034` — `repro_iss002` Parallel Test Contention Flake

- Measured directly on `target/debug/deps/atomic_switch_tests-ada2126b13b4ff93`:
  - `0.023s` pinned to 1 CPU (`taskset -c 0`)
  - `0.090s` warm standalone, `0.267s` cold standalone
  - Intermittent `>2.0s` timeout failure observed 3 times under parallel `cargo test --workspace --tests` (33 concurrent test binaries contending with `atomic_switch_tests.rs:127-130`'s unbounded `yield_now()` busy-spin loop and runtime construction inside `Duration::from_secs(2)`), plus leaked `ticker` thread on `Err` (`atomic_switch_tests.rs:150-152`).
