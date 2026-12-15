# Coding Specialist Review — Wave 5 Proposal (Round 1)

- **Reviewer:** `coding-specialist` (`a4f91da2-f562-44a4-b1f6-42e0e5ea7f16`)
- **Proposal:** `engineering/proposals/wave5-secondary-hardening.md`
- **Verdict:** `VOTE: REJECT`

## Blocking Defects
1. **`ISS-032` missed `catchup.rs:33, 35`:** `CalendarService::run_catchup_tick` uses `now - Duration::minutes(5)` and `now - Duration::days(30)` without checked subtraction (`now.checked_sub_signed(...).unwrap_or(DateTime::<Utc>::MIN_UTC)`).
2. **`ISS-032` `rrule::Tz` conversion overflow (`recurrence.rs:109-112`, `evaluator.rs:407-410`):** Calling `.with_timezone(&rrule_tz)` on `MIN_UTC`/`MAX_UTC` for non-UTC timezones (`Asia/Tokyo`, `America/New_York`) overflows `NaiveDate::{MIN,MAX}` inside `rrule`. Clamp query bounds inside `[MIN_UTC + Duration::days(1), MAX_UTC - Duration::days(1)]` (short-circuiting if empty) and include `crates/calendar/src/recurrence.rs` in §7 & §11.1, plus test non-UTC timezone extremes.
3. **`ISS-034` unconditional `ticker.join()` before `assert!`:** On a true `ISS-002` deadlock, `ticker` blocks permanently in `tick_active_emotion()` (`RwLock::write`), so unconditional `ticker.join()` before `assert!` would hang forever. Build `tokio::runtime` before `recv_timeout(10s)`, keep `if completed.is_ok() { let _ = ticker.join(); }`, set `stop` cleanly.

## Guardrails
- Update `BeaconsSnoozeTool` (`tools/beacons.rs:326`) to checked arithmetic too.
- In `gui.rs`, drop `slot` before calling `new_handle.update(..., window.remove_window())` on open-window race.
