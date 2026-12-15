# Wave 5 Proposal (Revision 2) — Secondary Discovery Hardening (`ISS-032`..`ISS-034`)

Addresses all Round 1 blocking defects & guardrails from `coding-specialist` and `programming-bug-expert`.

## 1–3. Issue IDs, Root Cause & Evidence
- `ISS-032` (MED, CONFIRMED): Unchecked `chrono::Duration::{minutes,hours,days}`, `DateTime +/-`, `NaiveDateTime +`, `.with_timezone(&rrule_tz)` at `MIN_UTC`/`MAX_UTC` boundaries, and `settings.rs:188` `cooldown_secs + 60` overflow. (`4/4` pre-fix panics recorded in `engineering/verification/reproduction/wave5.md`).
- `ISS-033` (LOW, CONFIRMED): `crates/app/src/gui.rs:85-128` holds `Rc<RefCell<Option<AnyWindowHandle>>>` borrows across GPUI callbacks; `crates/persona/src/manager.rs:364-365` computes `to_prompt_prose()` twice under `active` lock.
- `ISS-034` (LOW, CONFIRMED): `atomic_switch_tests.rs:109-157` includes Tokio runtime creation inside a `2s` timeout under parallel CI contention (`0.023s` pinned vs `>2.0s` intermittent flake).

## 4–6. Proposed Correction (Revised)
- **`ISS-032`:**
  1. `crates/agents/src/tools/beacons.rs:326` (`BeaconsSnoozeTool`) & `462` (`BeaconsCreateTool`): validate `expires_in_minutes` within `1..=525_600` (reject outside range via `ToolExecutionError::invalid_args`); use `TimeDelta::try_minutes(args.duration_minutes.clamp(1, 7 * 24 * 60))` + `checked_add_signed` in snooze.
  2. `crates/beacons/src/engine.rs:379`: use `TimeDelta::try_minutes(m.clamp(1, 525_600))` + `now.checked_add_signed(delta).unwrap_or(DateTime::<Utc>::MAX_UTC)`.
  3. `crates/beacons/src/evaluator.rs:389-425`: define `safe_rrule_utc(dt)` clamping to `[MIN_UTC + TimeDelta::days(2), MAX_UTC - TimeDelta::days(2)]`. Compute `win_start` with `checked_sub_signed(..., MIN_UTC)`, `win_end` with `checked_add_signed(..., MAX_UTC)`, clamp both + `ev.starts_at` via `safe_rrule_utc`, return `Ok(Vec::new())` if `win_start > win_end` OR `(win_start - start_clamped).num_days() > 3_650_000` (avoids 260k-year `RRuleSet::all` spin), and compute `ends_at = starts_at.checked_add_signed(dur).unwrap_or(DateTime::<Utc>::MAX_UTC)`.
  4. `crates/calendar/src/recurrence.rs:37, 57, 91, 111-112`: in `resolve_local_datetime`, use `naive.checked_add_signed(Duration::minutes(offset_min))` (`else { break; }`); in `validate_rrule` and `expand_rrule_occurrences`, clamp `dtstart_utc`, `eff_start`, and `window_end` via `safe_rrule_utc` (inside `[MIN_UTC + 2d, MAX_UTC - 2d]`) BEFORE `.with_timezone(&rrule_tz)` so non-UTC offsets (`Asia/Tokyo`, `America/New_York`) never overflow `NaiveDate::{MIN,MAX}`; return `Ok(Vec::new())` if clamped `eff_start > eff_end`.
  5. `crates/calendar/src/service.rs:158, 171, 347`: clamp `duration_minutes` to `5..=10_080` in `create_routine`; use `checked_sub_signed(..., MIN_UTC)` and `checked_add_signed(..., MAX_UTC)` in `list_events_in_window`.
  6. `crates/calendar/src/catchup.rs:33, 35, 124, 138, 161`: replace `now - Duration::minutes(5)` (`L33`) and `now - Duration::days(30)` (`L35`) with `now.checked_sub_signed(...).unwrap_or(DateTime::<Utc>::MIN_UTC)`; in `materialize_single` (`L124, 138`), use `TimeDelta::try_minutes(r.duration_minutes.clamp(5, 10_080))` + `checked_add_signed(..., MAX_UTC)`; in `format_upcoming_schedule` (`L161`), use `TimeDelta::try_hours(horizon_hours.clamp(1, 8_760))` + `checked_add_signed(..., MAX_UTC)`.
  7. `crates/library/src/scanner.rs:411`: `TimeDelta::try_hours(hours.clamp(1, 8_760))` + `checked_add_signed(..., MAX_UTC)`.
  8. `crates/ui/src/calendar/editors.rs:37, 51, 101`: replace `+ Duration::hours(1)` / `+ Duration::days(1)` / `+ TimeDelta::hours(1)` with `.checked_add_signed(...)` returning `Err("timestamp overflow ...")`.
  9. `crates/ui/src/beacons/settings.rs:188`: `cd_inc.cooldown_secs.saturating_add(60).min(86_400)`.
- **`ISS-033`:**
  1. `crates/app/src/gui.rs:85-128`: copy/take `Option<AnyWindowHandle>` from `progress_win`, immediately `drop` the `RefCell` borrow BEFORE calling `existing.update(...)`, `cx.open_window(...)`, `handle.update(...)`, or `window.remove_window()`. Re-borrow briefly afterward comparing `s.window_id() == handle.window_id()` (avoiding assuming `AnyWindowHandle: PartialEq`); on concurrent `open_window`, if `*slot` became `Some`, drop `slot` first before `new_handle.update(cx, |_, w, _| w.remove_window())`.
  2. `crates/persona/src/manager.rs:358-367`: compute `let emotion_inspector = session.emotion.inspector_view();` once and set `emotion_prose: emotion_inspector.prompt_prose.clone()`.
- **`ISS-034`:**
  1. `crates/persona/tests/atomic_switch_tests.rs:109-157`: build `tokio::runtime::Builder::new_current_thread()` BEFORE spawning worker & starting `rx.recv_timeout(Duration::from_secs(10))`; keep 500 concurrent `switch_persona(active_id)` calls + `tick_active_emotion()` contention; signal `stop.store(true, Ordering::Release)` and keep `if completed.is_ok() { let _ = ticker.join(); }` BEFORE `assert!(completed.is_ok(), ...)` (so genuine `RwLock` deadlocks still fail fast instead of hanging in `ticker.join()`).

## 7. Files Affected
- `crates/agents/src/tools/beacons.rs` (`BeaconsSnoozeTool`, `BeaconsCreateTool`)
- `crates/beacons/src/{engine,evaluator}.rs`
- `crates/calendar/src/{recurrence,service,catchup}.rs`
- `crates/library/src/scanner.rs`
- `crates/ui/src/calendar/editors.rs`, `crates/ui/src/beacons/settings.rs`
- `crates/app/src/gui.rs`, `crates/persona/src/manager.rs`
- `crates/persona/tests/atomic_switch_tests.rs` + boundary tests in `crates/{agents,beacons,calendar,ui}/tests/`.

## 8–17. Impact, Testing & Rollback
- Preserves all APIs, `<= 500` line limits, and DAG rules.
- Verify pre-fix `repro_wave5_panics` + non-UTC (`"Asia/Tokyo"`, `"America/New_York"`) extreme bounds + `run_catchup_tick(MIN_UTC)` + `BeaconsCreateTool` rejection + `build_create_event_cmd` near-`MAX_UTC` rejection + `atomic_switch_tests` + `./scripts/verify.sh` 8/8 + 2 manual mutation spot-checks (reverted via SHA-256).

## 11.1 Implementation Contract
- **Permitted:** Modify only §7 source files and tests in `crates/{agents,beacons,calendar,ui,persona}`.
- **Prohibited:** External dep changes, production `unwrap`/`todo!`, >500-line files, unconditional `ticker.join()` before `assert!` on timeout, relaxing `repro_iss002` iteration count.
- **Required:** Zero chrono/`RefCell` panic vectors across §7; `verify.sh` 8/8 clean.
