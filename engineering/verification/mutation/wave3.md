# Wave 3 Independent Mutation Spot-Check Report (`ISS-020`..`ISS-025`)

- **Role:** Independent Verification Engineer (Sections 14 & 15)
- **Date (UTC):** `2026-12-15`
- **Method:** One-at-a-time manual mutation of fixed Wave 3 production paths, execution of the corresponding regression binary, confirmation of test failure (`KILLED`), immediate surgical revert, SHA-256 byte-for-byte restoration verification, and full `./scripts/verify.sh` re-run after all reverts and report creation.

---

## 1. Pre-Mutation & Post-Revert SHA-256 Checksums

| File | Pre-Mutation SHA-256 | Post-Revert SHA-256 | Status |
|---|---|---|---|
| [recurrence.rs](file:///home/davidjackson/companion/crates/calendar/src/recurrence.rs) | `5b6d866d5d2e97c4f52a8cad85240a1b25642e2319406373928d2f443c7e1123` | `5b6d866d5d2e97c4f52a8cad85240a1b25642e2319406373928d2f443c7e1123` | **EXACT MATCH** |
| [evaluator.rs](file:///home/davidjackson/companion/crates/beacons/src/evaluator.rs) | `cca2e11dea9defc68b7ed7e75d77fbb6629ce93c98267ff2779e1c0cb10534cb` | `cca2e11dea9defc68b7ed7e75d77fbb6629ce93c98267ff2779e1c0cb10534cb` | **EXACT MATCH** |
| [runtime.rs](file:///home/davidjackson/companion/crates/app/src/runtime.rs) | `462b3e5186c60fab3ec355d3d67781684d7bedc5805735435277c08c94c82fc` | `462b3e5186c60fab3ec355d3d67781684d7bedc5805735435277c08c94c82fc` | **EXACT MATCH** |

---

## 2. Spot-Check Results

### Spot-Check 1 — `ISS-020`: Remove `trunc_subsecs` in `crates/calendar/src/recurrence.rs`
- **Target:** [recurrence.rs](file:///home/davidjackson/companion/crates/calendar/src/recurrence.rs#L15-L92)
- **Mutant Injected:** Removed `trunc_subsecs` helper and `Timelike` import, passing raw `dtstart_utc` and `window_start` directly to `rrule` validation/expansion in `validate_rrule` and `expand_rrule_occurrences`.
- **Command:** `cargo test -p companion-calendar --test repro_wave3_calendar`
- **Observed Result (`EXIT:101`):** `4 passed; 1 failed` (`0.02s`)
  - **KILLED by:** `repro_iss020_rrule_subsecond_truncation_misses_first_occurrence`
  - **Failure Output:**
    ```text
    thread 'repro_iss020_rrule_subsecond_truncation_misses_first_occurrence' (236980) panicked at crates/calendar/tests/repro_wave3_calendar.rs:40:5:
    assertion `left == right` failed: routine created with subsecond timestamp must materialize today's first occurrence
      left: 0
     right: 1
    ```
- **Outcome:** **KILLED** — reverted immediately; SHA-256 verified (`5b6d866d...`).

### Spot-Check 2 — `ISS-021`: Guard `summary.changed_count += 1` inside `if out.should_toast`
- **Target:** [evaluator.rs](file:///home/davidjackson/companion/crates/beacons/src/evaluator.rs#L247-L310)
- **Mutant Injected:** Moved `summary.changed_count += 1` back inside `if out.should_toast && let Some(b) = out.beacon` for both calendar upcoming and task overdue evaluation loops in `evaluate_tick`.
- **Command:** `cargo test -p companion-beacons --test repro_wave3_beacons`
- **Observed Result (`EXIT:101`):** `7 passed; 1 failed` (`0.04s`)
  - **KILLED by:** `repro_iss021_evaluate_tick_reports_changed_count_for_advisory_event_and_actionable_task`
  - **Failure Output:**
    ```text
    thread 'repro_iss021_evaluate_tick_reports_changed_count_for_advisory_event_and_actionable_task' (237553) panicked at crates/beacons/tests/repro_wave3_beacons.rs:70:5:
    assertion `left == right` failed: new Advisory event + Actionable task beacons must increment changed_count so UI refreshes
      left: 0
     right: 2
    ```
- **Outcome:** **KILLED** — reverted immediately; SHA-256 verified (`cca2e11d...`).

### Spot-Check 3 — `ISS-023`: Move `calendar.run_catchup_tick` back before `spawn_beacon_event_listener`
- **Target:** [runtime.rs](file:///home/davidjackson/companion/crates/app/src/runtime.rs#L126-L210)
- **Mutant Injected:** Removed `spawn_beacon_event_listener(...)` from before `CalendarService::new` / `calendar.run_catchup_tick` and restored it inside `heartbeat_handle` startup after `run_catchup_tick` had already published and discarded `CalendarReminderDue`.
- **Command:** `cargo test -p companion --test repro_wave3_app`
- **Observed Result (`EXIT:101`):** `2 passed; 1 failed` (`3.10s`)
  - **KILLED by:** `repro_iss023_startup_unfired_due_reminder_creates_beacon`
  - **Failure Output:**
    ```text
    thread 'repro_iss023_startup_unfired_due_reminder_creates_beacon' (238846) panicked at crates/app/tests/repro_wave3_app.rs:118:5:
    due unfired reminder at startup must produce an Attention Beacon, not be dropped before listener subscribes
    ```
- **Outcome:** **KILLED** — reverted immediately; SHA-256 verified (`462b3e51...`).

---

## 3. Clean Revert & Post-Revert Gate Confirmation

- **Mutation Kill Rate:** `3 / 3` (`100%`)
- **Stray Mutations Remaining:** `0` (`sha256sum` exact match across all 3 files)
- **Post-Revert Full Verification (`./scripts/verify.sh`):** Executed after all reverts and report creation — **8/8 gates passed (`EXIT:0`)**.
