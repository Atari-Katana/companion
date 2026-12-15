# Wave 3 Pre-Fix Reproduction Log (`ISS-020`..`ISS-025`)

- **Baseline Commit:** `79be630` (`main`, unmodified `crates/*/src/**` and `migrations/**`)
- **Toolchain:** `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1 (5f94df478 2026-08-27)`
- **Date (UTC):** `2026-12-15`

## Summary Matrix

| Issue | Test Binary | Pre-Fix Result |
|---|---|---|
| `ISS-020` | `companion-calendar --test repro_wave3_calendar` | 0 passed; 5 failed (subsecond rrule, in-progress recurrence, nonexistent dep, clock skew, `Scheduled -> Scheduled` sync) |
| `ISS-021` & `ISS-022` | `companion-beacons --test repro_wave3_beacons` | 0 passed; 8 failed (`changed_count`, dedup collision, task cooldown/respawn, recurrence #2, runtime auto-resolve, expired snooze toast, `kind_json` drop, `list_for_scope(None)`/`from_scope_key`) |
| `ISS-023`..`ISS-025` | `companion --test repro_wave3_app` | 0 passed; 3 failed (startup reminder dropped, settings reset across restart, `"New Chat"` never renames) |

## Observed Command Runs & Exact Failing Outputs

### 1. `cargo test -p companion-calendar --test repro_wave3_calendar -- --nocapture` (`EXIT:101`)
`test result: FAILED. 0 passed; 5 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s`

- `repro_iss020_rrule_subsecond_truncation_misses_first_occurrence` — **FAILED**:
  `panicked at crates/calendar/tests/repro_wave3_calendar.rs:40:5: assertion 'left == right' failed: routine created with subsecond timestamp must materialize today's first occurrence` (`left: 0`, `right: 1`)
- `repro_iss020_list_events_in_window_includes_in_progress_recurring_event` — **FAILED**:
  `panicked at crates/calendar/tests/repro_wave3_calendar.rs:72:5: assertion 'left == right' failed: in-progress recurring event (14:00..15:00 queried at 14:15) must be returned` (`left: 0`, `right: 1`)
- `repro_iss020_add_task_dependency_rejects_nonexistent_with_not_found` — **FAILED**:
  `panicked at crates/calendar/tests/repro_wave3_calendar.rs:100:5: add_task_dependency with nonexistent target must return CalendarError::NotFound, got: Err(Storage(Sqlx(Database(SqliteError { code: 787, message: "FOREIGN KEY constraint failed" }))))`
- `repro_iss020_run_catchup_tick_handles_backward_clock_skew` — **FAILED**:
  `panicked at crates/calendar/tests/repro_wave3_calendar.rs:137:5: run_catchup_tick must tolerate backward clock skew (last_processed > now), got: Err(InvalidRange("window_end must be >= window_start"))`
- `repro_iss020_update_event_status_scheduled_noop_preserves_in_progress_task` — **FAILED**:
  `panicked at crates/calendar/tests/repro_wave3_calendar.rs:191:5: assertion 'left == right' failed: Scheduled -> Scheduled sync must preserve linked task's InProgress status` (`left: Todo`, `right: InProgress`)

### 2. `cargo test -p companion-beacons --test repro_wave3_beacons -- --nocapture` (`EXIT:101`)
`test result: FAILED. 0 passed; 8 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s`

- `repro_iss021_evaluate_tick_reports_changed_count_for_advisory_event_and_actionable_task` — **FAILED**:
  `panicked at crates/beacons/tests/repro_wave3_beacons.rs:70:5: assertion 'left == right' failed: new Advisory event + Actionable task beacons must increment changed_count so UI refreshes` (`left: 0`, `right: 2`)
- `repro_iss021_same_dedup_key_across_personas_must_not_collide` — **FAILED**:
  `panicked at crates/beacons/tests/repro_wave3_beacons.rs:131:5: assertion 'left != right' failed: same dedup_key under distinct personas must create isolated beacons, not collide` (`left: BeaconId(01a277c1-d7f3-7649-b4e6-50441730fbb7)`, `right: BeaconId(01a277c1-d7f3-7649-b4e6-50441730fbb7)`)
- `repro_iss021_task_cooldown_does_not_bleed_and_dismissed_task_does_not_respawn` — **FAILED**:
  `panicked at crates/beacons/tests/repro_wave3_beacons.rs:183:5: dismissing Task 1 must not suppress Task 2's overdue beacon`
- `repro_iss021_recurring_event_second_occurrence_triggers_calendar_upcoming` — **FAILED**:
  `panicked at crates/beacons/tests/repro_wave3_beacons.rs:231:5: recurring event occurrence #2 must trigger CalendarUpcoming beacon`
- `repro_iss021_runtime_auto_resolves_done_task_and_healthy_engine` — **FAILED**:
  `panicked at crates/beacons/tests/repro_wave3_beacons.rs:270:5: evaluate_tick must auto-resolve TaskOverdue beacon once task is Done`
- `repro_iss021_expired_snoozed_beacon_expires_without_stale_toast` — **FAILED**:
  `panicked at crates/beacons/tests/repro_wave3_beacons.rs:365:5: expired snoozed beacon must NOT fire a stale Urgent toast`
- `repro_iss022_escalating_acknowledged_beacon_persists_updated_kind_json` — **FAILED**:
  `panicked at crates/beacons/tests/repro_wave3_beacons.rs:437:5: assertion 'left == right' failed: transition_beacon_tx must persist updated kind_json when escalating Acknowledged beacon` (`left: VerificationDiscrepancy { ..., discrepancy_count: 1 }`, `right: VerificationDiscrepancy { ..., discrepancy_count: 4 }`)
- `repro_iss022_malformed_scope_key_fails_closed_and_none_scope_excludes_persona_beacons` — **FAILED**:
  `panicked at crates/beacons/tests/repro_wave3_beacons.rs:468:5: list_for_scope(None, ...) must NOT leak persona-private beacons`

### 3. `cargo test -p companion --test repro_wave3_app -- --nocapture` (`EXIT:101`)
`test result: FAILED. 0 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.30s`

- `repro_iss023_startup_unfired_due_reminder_creates_beacon` — **FAILED**:
  `panicked at crates/app/tests/repro_wave3_app.rs:118:5: due unfired reminder at startup must produce an Attention Beacon, not be dropped before listener subscribes`
- `repro_iss024_settings_persist_across_app_runtime_restart` — **FAILED**:
  `panicked at crates/app/tests/repro_wave3_app.rs:218:5: verify_enabled must persist across restart`
- `repro_iss025_new_conversation_auto_renames_on_first_message_and_updates_ui` — **FAILED**:
  `panicked at crates/app/tests/repro_wave3_app.rs:320:5: assertion 'left == right' failed: NewConversation 01a277c1-b733-72fc-915b-d3ad594c8a33 must auto-rename from 'New Chat' in SQLite` (`left: "New Chat"`, `right: "Plan my Rust sprint"`)
