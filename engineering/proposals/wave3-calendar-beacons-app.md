# Wave 3 Proposal & Implementation Contract: Calendar, Beacons & App Wiring (`ISS-020`..`ISS-025`)

## 1. Issue IDs & Metadata
| ID | Wave | Sev | Priority | Confidence | Subsystem |
|---|---|---|---|---|---|
| `ISS-020` | W3 | HIGH | P1 | CONFIRMED | `calendar` |
| `ISS-021` | W3 | CRIT | P0 | CONFIRMED | `beacons` |
| `ISS-022` | W3 | CRIT | P0 | CONFIRMED | `storage` / `core` / `beacons` |
| `ISS-023` | W3 | HIGH | P1 | CONFIRMED | `app` |
| `ISS-024` | W3 | MED | P2 | CONFIRMED | `app` |
| `ISS-025` | W3 | MED | P2 | CONFIRMED | `app` |

Pre-fix reproduction log: [wave3.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave3.md).

## 2. Executive Summary & Scope
Fixes five scheduling/recurrence/sync defects in `companion-calendar` (`ISS-020`), eight evaluator/lifecycle/isolation/persistence defects across `companion-core`, `companion-storage`, and `companion-beacons` including SQLite migration `006_beacon_scope_isolation.sql` (`ISS-021`, `ISS-022`), and three startup/persistence/UX wiring defects in `crates/app` (`ISS-023`..`ISS-025`) while maintaining `<= 500` lines across every repository file and full backward compatibility on public APIs.

## 3. Root Cause Analysis (RCA)
- **`ISS-020` (`crates/calendar/src/{recurrence.rs, service.rs, catchup.rs, sync.rs}`)**:
  1. `validate_rrule` (`recurrence.rs:53`) and `expand_rrule_occurrences` (`L87, L104-109`) pass `dtstart_utc` and `window_start` with subsecond nanoseconds intact into `rrule::RRuleSet`. Because `rrule` generates occurrences at whole-second precision (`0ns`), a routine created at `Utc::now()` (`ns > 0`) yields `occ (0ns) < dtstart (ns > 0)`, silently dropping today's first occurrence (`FREQ=DAILY;COUNT=1` -> 0 materializations).
  2. `list_events_in_window` (`service.rs:153-168`) passes `window_start` directly as the lower bound to `expand_rrule_occurrences`, dropping any recurring occurrence currently in progress (`14:00..15:00` queried at `14:15`) unlike non-recurring events (`L169`).
  3. `add_task_dependency` (`service.rs:217-239`) omits existence checks for `depends_on` (unlike `create_task` at `L193`), propagating raw SQLite `FOREIGN KEY constraint failed` (`CalendarError::Storage`) instead of `CalendarError::NotFound`.
  4. `run_catchup_tick` (`catchup.rs:35`) computes `bounded_start = last_processed.max(now - 30d)` without `.min(now)`; backward clock skew (`last_processed > now`) passes `window_start > now` to `expand_rrule_occurrences`, failing with `CalendarError::InvalidRange`.
  5. `update_event_status` (`sync.rs:58-62, 80-85`) maps `EventStatus::Scheduled -> TaskStatus::Todo` whenever `t.status != Todo`, resetting linked `TaskStatus::InProgress` / `Blocked` tasks back to `Todo` on `Scheduled -> Scheduled` updates.
- **`ISS-021` & `ISS-022` (`crates/core/src/beacons.rs`, `crates/storage/src/{pool.rs, repo_beacons.rs, repo_beacons_codec.rs}`, `crates/storage/migrations/005_phase6_beacons.sql`, `crates/beacons/src/{engine.rs, evaluator.rs, lifecycle.rs, producers.rs}`)**:
  1. `evaluate_tick` (`evaluator.rs:190-196, 238-244`) increments `summary.changed_count` only when `out.should_toast` is `true`, silently omitting UI refreshes (`BeaconEvaluatorSubscriber` at `subscribers.rs:328`) for all `Ambient`, `Advisory`, and `Actionable` beacons; meanwhile `emit_or_update` performs redundant SQLite `UPDATE`s even on steady-state ticks and ignores caller `now` (`engine.rs:131`).
  2. `005_phase6_beacons.sql:26-28` defines `idx_beacons_open_dedup` on `(dedup_key)` globally without `scope_key`; `repo_beacons.rs:221` (`find_open_by_dedup_key`) and `engine.rs:151` look up open beacons without `scope_key`, causing cross-persona collisions.
  3. `last_terminal_timestamp(kind_key)` (`repo_beacons.rs:292-317`, `engine.rs:212`) checks cooldown globally by `kind_key` across all tasks/personas (so dismissing Task 1 suppresses Task 2 for 30m), and `evaluate_tick` re-emits dismissed `task:overdue:{id}` once cooldown expires, causing dismissed `Urgent` tasks to respawn indefinitely.
  4. `evaluate_tick` (`evaluator.rs:153-197`) iterates raw `cal_repo.list_events()` without expanding `ev.rrule`, never triggering `CalendarUpcoming` for occurrence #2+, and uses `dedup_key = "calendar:event:{id}"` without occurrence timestamp for recurring instances.
  5. `evaluate_tick` lacks runtime auto-resolution for `Done`/`Cancelled`/deleted tasks and `Completed`/`Cancelled`/deleted events (`reconcile_startup` only), and `producers.rs:31-33` returns `Ok(None)` on `EngineHealthChanged { state: Healthy }`, leaving `"engine:health:status"` `Active`.
  6. `evaluator.rs:117-129` wakes `Snoozed` beacons *before* checking `expires_at <= now` (firing stale `Urgent` toasts) and `lifecycle.rs:125` omits `BeaconState::Snoozed { .. }` from `TransitionAction::Expire`.
  7. `transition_beacon_tx` (`repo_beacons.rs:115-132`) omits `kind_key`, `kind_json`, and `inject_into_context` in its `UPDATE`, dropping updated `kind` payloads on `Acknowledged` escalation; `engine.rs:181-197` skips `validate_and_apply_transition` / `beacon_events` audit rows on `Active` escalations and never wakes `Snoozed` on `Critical` escalation; `evaluate_tick` never refreshes salience decay for active non-calendar/task beacons.
  8. `producers.rs:175-179` omits `task_id` from `calendar:reminder:{event_id}:{ts}` `dedup_key`, colliding same-second task reminders.
  9. `BeaconScope::from_scope_key` (`crates/core/src/beacons.rs:37-41`) falls back to `BeaconScope::Global` on malformed keys (`"persona:not-a-uuid"`), and `repo_beacons.rs:247,255` uses `(?1 IS NULL OR ...)` in `list_for_scope(None, ...)`, leaking persona-private beacons.
- **`ISS-023` (`crates/app/src/{runtime.rs, commands_beacons.rs}`)**:
  `AppRuntime::start` (`runtime.rs:111`) runs `calendar.run_catchup_tick(...)` *before* `spawn_beacon_event_listener` (`L187`) subscribes to `event_bus`, permanently marking due reminders `fired_at` with 0 beacons created. `spawn_beacon_event_listener` (`commands_beacons.rs:179-181`) logs `RecvError::Lagged` without reconciling missed beacons.
- **`ISS-024` (`crates/app/src/{runtime.rs, commands.rs, commands_beacons.rs}`)**:
  `SetFocusMode`, `UpdateQuietHours`, `SetVerificationEnabled`, and `SetToolsEnabled` mutate in-memory state only without calling `repo.set_app_state`, and `AppRuntime::start` never loads persisted values from `app_state`.
- **`ISS-025` (`crates/app/src/turn_runner.rs`)**:
  `dispatch_send_message` (`turn_runner.rs:84`) checks `c.title == "General"` only (ignoring `"New Chat"` from `UiCommand::NewConversation`) and never updates `PersonaManager` or emits `UiEvent::Hydrated`, leaving the UI sidebar stale.

## 4. Supporting Evidence
All 16 pre-fix reproduction tests fail against baseline `79be630` ([wave3.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave3.md)):
- `repro_wave3_calendar`: 0 passed, 5 failed (`materialized_count == 0`, `in_window.len() == 0`, `Err(Storage(FK))`, `Err(InvalidRange)`, `left: Todo, right: InProgress`).
- `repro_wave3_beacons`: 0 passed, 8 failed (`changed_count == 0`, colliding `BeaconId`, Task 2 blocked, occurrence #2 missing, TaskOverdue stays Active, stale Urgent toast, `discrepancy_count: 1`, `list_for_scope(None)` leaks `Persona(A)`).
- `repro_wave3_app`: 0 passed, 3 failed (0 beacons for startup due reminder, `verify_enabled` reset to `false`, title remains `"New Chat"`).

## 5. Existing Behavior vs. Desired Behavior
| Issue | Existing Behavior | Desired Behavior |
|---|---|---|
| `ISS-020` | Subsecond `dtstart` drops occ #1; in-progress recurrence dropped; FK error on missing dep; clock skew `InvalidRange`; `Scheduled->Scheduled` resets `InProgress` | Whole-second normalized `dtstart`/`window_start`; `(window_start - dur)` search + overlap filter; `NotFound` check on `depends_on`; `last_processed.min(now)`; `task_to_event_status(t.status) != new_status` guard |
| `ISS-021` | `changed_count` ignores `<Urgent`; global cooldown/respawn; no recurrence expansion; no runtime auto-resolve/health clear; wakes expired snooze; no `Active` audit or `Critical` wake; task reminder dedup collision; ignores `now` & decay | `changed` bool tracks material updates; scoped `(scope_key, dedup_key)` cooldown & dismissed-entity suppression; RRULE expansion in evaluator; runtime resolve + `Healthy` resolve; expiry before snooze wake (`Snoozed -> Expired`); audit `Active`/`Critical` escalations; `task_id` in reminder key; `emit_or_update_at(..., now)` + salience refresh |
| `ISS-022` | Global unique `dedup_key` index; `transition_beacon_tx` drops `kind_json`; `from_scope_key` fails open to `Global`; `list_for_scope(None)` leaks persona rows | Migration `006` `UNIQUE (scope_key, dedup_key)`; `transition_beacon_tx` updates `kind_key`/`kind_json`/`inject_into_context`; `from_scope_key -> Option<Self>` + `CorruptData`; `list_for_scope(None)` restricts to `scope_key = 'global'` |
| `ISS-023` | `run_catchup_tick` runs before listener subscribes; `Lagged` only logs | Subscribe/spawn listener before `run_catchup_tick`; `Lagged` triggers `evaluate_tick` + `emit_beacons_state` |
| `ISS-024` | Focus/QuietHours/Verify/Tools reset on restart | Persisted in `app_state` and restored in `AppRuntime::start` before initial `UiEvent` emission |
| `ISS-025` | Only `"General"` renames in DB; `"New Chat"` & UI stay stale | Auto-renames `"General"` and `"New Chat"` (trimmed `<= 36` chars), syncs `PersonaManager` + emits `UiEvent::Hydrated` |

## 6. Proposed Technical Correction
1. **`ISS-020` (`crates/calendar/src/{recurrence.rs, service.rs, catchup.rs, sync.rs}`)**:
   - In `recurrence.rs`: add helper `trunc_subsecs(dt: DateTime<Utc>) -> DateTime<Utc>` (`dt.with_nanosecond(0).unwrap_or(dt)`). Apply to `dtstart_utc` in `validate_rrule` and `expand_rrule_occurrences`, and truncate `window_start` in `expand_rrule_occurrences` (preserving `window_end >= window_start` check on caller inputs before truncation, clamping `eff_start = trunc_subsecs(window_start).min(window_end)`).
   - In `service.rs::list_events_in_window`: for recurring events, compute `dur = ev.ends_at.signed_duration_since(ev.starts_at).max(Duration::zero())` and `search_start = (window_start - dur).max(ev.starts_at)`; if `search_start <= window_end`, expand `[search_start, window_end]` and push instances satisfying `instance.ends_at >= window_start && instance.starts_at <= window_end`.
   - In `service.rs::add_task_dependency`: validate `self.repo.get_task(depends_on).await?.is_none()` -> `Err(CalendarError::NotFound(format!("dependency task {depends_on}")))` and `task_id` existence before cycle check.
   - In `catchup.rs::run_catchup_tick`: clamp `let bounded_start = last_processed.min(now).max(now - Duration::days(30));`.
   - In `sync.rs::update_event_status`: guard linked task update with `Some(t) if task_to_event_status(t.status) != new_status => Some((t_id, mapped))`.
2. **`ISS-022` (`crates/core/src/beacons.rs`, `crates/storage/migrations/006_beacon_scope_isolation.sql`, `crates/storage/src/{pool.rs, repo_beacons.rs, repo_beacons_codec.rs}`)**:
   - Change `BeaconScope::from_scope_key(raw: &str) -> Option<Self>`: `"global" => Some(Self::Global)`, `"persona:<uuid>" => id.parse().ok().map(Self::Persona)`, else `None`. In `repo_beacons_codec.rs::decode_beacon_row`, map `None` to `StorageError::CorruptData { field: "attention_beacons.scope_key", details: scope_raw }`.
   - Add `crates/storage/migrations/006_beacon_scope_isolation.sql` and register version `6` in `pool.rs::MIGRATIONS`:
     `DROP INDEX IF EXISTS idx_beacons_open_dedup; CREATE UNIQUE INDEX IF NOT EXISTS idx_beacons_open_dedup ON attention_beacons(scope_key, dedup_key) WHERE state_kind IN ('active', 'acknowledged', 'snoozed');`
   - In `repo_beacons.rs` (keeping `<= 500` lines by delegating any extra SQL/row helpers to `repo_beacons_codec.rs`):
     - `transition_beacon_tx`: serialize `kind_json` and update `kind_key`, `kind_json`, and `inject_into_context` in `UPDATE attention_beacons`.
     - `list_for_scope(None, ...)`: query `scope_key = 'global'` exclusively when `persona_id.is_none()`.
     - Add `find_open_by_scope_and_dedup_key(&self, scope: BeaconScope, dedup_key: &str)` and scoped cooldown/dismiss queries (`last_terminal_for_scope_key` / `latest_terminal_for_scope_and_dedup`) while preserving existing public method signatures (`find_open_by_dedup_key`, `last_terminal_timestamp`) for backward compatibility.
3. **`ISS-021` (`crates/beacons/Cargo.toml`, `crates/beacons/src/{engine.rs, evaluator.rs, lifecycle.rs, producers.rs}`)**:
   - Keep `EmitOutcome { beacon, should_toast }` unchanged. Add `pub async fn emit_or_update_at(&self, draft, actor, active_pad, now)` (with `emit_or_update` delegating with `Utc::now()`) and internal `emit_or_update_tracked(..., now) -> Result<(EmitOutcome, bool), BeaconError>`:
     - Lookup open beacon via `find_open_by_scope_and_dedup_key(draft.scope, &draft.dedup_key)`.
     - Skip redundant SQLite `UPDATE` + `BeaconUpdated` when `severity`, `title`, `summary`, `kind`, `expires_at`, and `salience` (within `0.005`) are unchanged (returning `(outcome, false)`).
     - On `escalated`: wake `Snoozed` if `draft.severity == BeaconSeverity::Critical`, audit ALL `Active`/`Acknowledged`/`Snoozed` escalations via `validate_and_apply_transition(..., Escalate)` + `transition_beacon_tx`.
     - On cooldown/dismiss gating: check scoped `(scope_key, dedup_key)` for entity-bound kinds (`task_overdue`, `calendar_upcoming`, `routine_due`, `verification_discrepancy`, `agent_action_required`, `engine_health`) and `(scope_key, kind_key)` for `custom`/`library_new_files`/`emotion_shift`/`memory_consolidation`; suppress re-spawn if the latest terminal beacon for that `(scope_key, dedup_key)` is `Dismissed` with the same `TaskOverdue.due_at` / `CalendarUpcoming.starts_at`.
   - In `lifecycle.rs`: permit `BeaconState::Snoozed { .. }` in `TransitionAction::Expire` and `TransitionAction::Escalate` (for `Critical` wake).
   - In `evaluator.rs` (adding `rrule` and `chrono-tz` workspace deps to `crates/beacons/Cargo.toml` — zero crate-DAG change):
     - Expand recurring `CalendarEvent`s (`ev.rrule`) in `[now - 5m, now + 35m]` using subsecond-normalized `dtstart` and emit `dedup_key = format!("calendar:event:{}:{}", ev.id, occ_start.timestamp())`, `expires_at = Some(occ_start + dur)`.
     - In `reconcile_startup` and `evaluate_tick`: auto-resolve `TaskOverdue` (missing/`Done`/`Cancelled`/`due_at > now`) and `CalendarUpcoming` (missing/`Completed`/`Cancelled`); check TTL/stale expiry **before** `WakeFromSnooze`; refresh salience decay (`|new - old| >= 0.01`) on open `Active` beacons using `now` without redundant writes; increment `changed_count` whenever `changed == true` regardless of `should_toast`.
   - In `producers.rs`: resolve open `"engine:health:status"` on `EngineHealthChanged { state: Healthy }`; include `task_id` in `CalendarReminderDue` `dedup_key` (`calendar:reminder:{event_id|none}:{task_id|none}:{ts}`).
4. **`ISS-023`..`ISS-025` (`crates/app/src/{runtime.rs, commands.rs, commands_beacons.rs, turn_runner.rs}`, plus helper module `settings_store.rs` if `runtime.rs` approaches 450L)**:
   - **`ISS-023`**: Initialize `beacons` (with restored `QuietHoursConfig`) and call `spawn_beacon_event_listener` **before** `calendar.run_catchup_tick(Utc::now())` in `runtime.rs::start`. In `commands_beacons.rs`, on `RecvError::Lagged`, invoke `beacons.evaluate_tick(Utc::now(), pad)` and `emit_beacons_state`.
   - **`ISS-024`**: Persist `"beacons_quiet_config"`, `"verify_enabled"`, and `"tools_enabled"` in `app_state` via `ChatRepository::set_app_state` inside `commands.rs` (`SetVerificationEnabled`, `SetToolsEnabled`) and `commands_beacons.rs` (`SetFocusMode`, `UpdateQuietHours`). Restore all three in `AppRuntime::start` before initializing `BeaconService`, `verify_enabled`/`tools_enabled` atomics, and initial `UiEvent`s.
   - **`ISS-025`**: In `turn_runner.rs` (moving conversation auto-rename + `Hydrated` emission into a compact helper so `turn_runner.rs` stays `<= 500` lines, currently 483L): match `c.title == "General" || c.title == "New Chat"`, take up to 36 trimmed chars (if non-empty), call `repo.rename_conversation(conversation_id, &snippet)`, refresh `persona_mgr.select_conversation(conversation_id)`, and send `UiEvent::Hydrated` so the sidebar updates immediately.

## 7. Affected Files, Functions & Line References
- `crates/calendar/src/{recurrence.rs, service.rs, catchup.rs, sync.rs}` (currently 115L, 367L, 205L, 86L).
- `crates/core/src/beacons.rs` (`BeaconScope::from_scope_key`, currently 392L).
- `crates/storage/migrations/006_beacon_scope_isolation.sql` (new) & `crates/storage/src/{pool.rs, repo_beacons.rs, repo_beacons_codec.rs}` (currently 210L, 386L, 122L).
- `crates/beacons/Cargo.toml` & `crates/beacons/src/{engine.rs, evaluator.rs, lifecycle.rs, producers.rs}` (currently 394L, 295L, 138L, 271L).
- `crates/app/src/{runtime.rs, commands.rs, commands_beacons.rs, turn_runner.rs}` (currently 418L, 379L, 194L, 483L) + optional `crates/app/src/settings_store.rs` to keep `runtime.rs` & `turn_runner.rs` well below 500 lines.

## 8. Architectural & Layering Implications
Preserves the strict unidirectional DAG (`docs/architecture.md`): `companion-beacons` adds only workspace utility crates `rrule` and `chrono-tz` (zero new `companion-*` dependencies), `companion-core` remains Layer 0, `companion-storage` Layer 1, `companion-calendar`/`companion-beacons` Layer 2, `companion` (`crates/app`) Layer 4. All files remain `<= 500` lines with `#![deny(missing_docs)]` and `#![forbid(unsafe_code)]`.

## 9. Performance & Resource Implications
- Skipping no-op SQLite `UPDATE`s in `emit_or_update_at` and steady-state `evaluate_tick` eliminates needless 5-second WAL writes and UI re-renders.
- Scoped `idx_beacons_open_dedup(scope_key, dedup_key)` retains O(log N) lookup latency.

## 10. Compatibility & Migration Implications
- Additive SQLite migration `006_beacon_scope_isolation.sql` cleanly rebuilds `idx_beacons_open_dedup`; existing databases upgrade automatically on `Database::open`.
- `EmitOutcome`, `TickEvaluationSummary`, `BeaconService::emit_or_update`, `BeaconRepository::{find_open_by_dedup_key, last_terminal_timestamp}` remain backward-compatible.
- `BeaconScope::from_scope_key` changes return type from `Self` to `Option<Self>` (checked across workspace: only 2 call sites in `repo_beacons_codec.rs` and `core/src/beacons.rs` tests, plus `repro_wave3_beacons.rs`).

## 11. Regression Risks & Mitigations
- **Risk**: `crates/beacons/tests/beacons_tests.rs:264` asserts `Global` `custom:cooldown_check` is suppressed after dismissing a `Persona(persona_a)` `Custom` beacon. **Mitigation**: Scope cooldown for `Custom` to `(scope_key, kind_key)` to enforce strict persona isolation and update `beacons_tests.rs:264` to `BeaconScope::Persona(persona_a)` (or document explicitly).
- **Risk**: `turn_runner.rs` (483L) or `repo_calendar.rs` (454L) exceeding 500 lines. **Mitigation**: Keep `repo_calendar.rs` untouched; extract rename/settings helpers out of `turn_runner.rs`/`runtime.rs` into `settings_store.rs`.

## 12. Alternatives Considered & Rejections
1. **Adding `companion-beacons -> companion-calendar` dependency**: Rejected to avoid coupling sibling Layer-2 services when `rrule` + `chrono-tz` provide pure expansion directly.
2. **Adding a new `UiEvent::ConversationRenamed` variant**: Rejected to keep `crates/ui` untouched and leverage existing `UiEvent::Hydrated` handling in `ChatWorkspaceView::apply_ui_event`.

## 13. Testing Methodology
Run `repro_wave3_calendar`, `repro_wave3_beacons`, `repro_wave3_app`, additional Stage B acceptance tests (covering `Active` escalation audit, `Critical` snooze wake, `task_id` reminder dedup, `Lagged` reconciliation, `"General"` + `"New Chat"` UI rename, `CorruptData` on malformed `scope_key`), and full `./scripts/verify.sh`.

## 14. Acceptance Criteria
1. All 16 tests across `repro_wave3_calendar`, `repro_wave3_beacons`, and `repro_wave3_app` pass.
2. Additional Stage B acceptance tests cover every edge case in §6 without regressions.
3. `./scripts/verify.sh` passes all 8/8 gates (`<= 500` lines/file enforced).

## 15. Rollback Strategy
Revert Stage B commit cleanly; on existing DBs, re-applying `005` index definition reverses `006_beacon_scope_isolation.sql`.

## 16. Explicit Implementation Contract
- **Permitted Modifications (Stage B)**: `crates/calendar/src/{recurrence.rs, service.rs, catchup.rs, sync.rs}`, `crates/core/src/beacons.rs`, `crates/storage/migrations/006_beacon_scope_isolation.sql`, `crates/storage/src/{pool.rs, repo_beacons.rs, repo_beacons_codec.rs}`, `crates/beacons/Cargo.toml`, `crates/beacons/src/{engine.rs, evaluator.rs, lifecycle.rs, producers.rs}`, `crates/app/src/{runtime.rs, commands.rs, commands_beacons.rs, turn_runner.rs, lib.rs}` (plus new `crates/app/src/settings_store.rs` if needed for `<= 500` lines), `crates/beacons/tests/beacons_tests.rs:264` (scope-aligned cooldown fixture) and `repro_wave3_beacons.rs` (`from_scope_key -> Option`), plus additive Stage B tests in `crates/{core,storage,calendar,beacons,app}/tests/`.
- **Prohibited Modifications**: Do NOT modify `crates/ui/**`, `crates/storage/src/repo_calendar.rs` (454L), `EmitOutcome` public fields, or `docs/architecture.md` crate DAG. Zero files `> 500` lines.
- **Preserved Interfaces**: `CalendarService` public methods, `BeaconService::{emit_or_update, transition, list_for_persona}`, `BeaconRepository::{find_open_by_dedup_key, last_terminal_timestamp}`, `UiCommand`/`UiEvent`, and `AppRuntime::{start, shutdown}`.
- **Tests That Must Pass**: `cargo test -p companion-calendar --test repro_wave3_calendar`, `cargo test -p companion-beacons --test repro_wave3_beacons`, `cargo test -p companion --test repro_wave3_app`, and full `./scripts/verify.sh` (8/8 gates).

## 17. Sign-Off Checklist
- [ ] `ISS-020`..`ISS-025` implemented within §16 Contract
- [ ] All 16 pre-fix reproduction tests and §14 acceptance tests pass
- [ ] Zero files > 500 lines; `#![deny(missing_docs)]` and `#![forbid(unsafe_code)]` intact
- [ ] `./scripts/verify.sh` 8/8 gates pass
