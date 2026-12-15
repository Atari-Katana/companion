# Programming Bug Expert Review — Wave 5 Proposal (Round 1)

- **Reviewer:** `programming-bug-expert` (`25f8feca-64f8-4c88-9ccf-527dc855c7bd`)
- **Proposal:** `engineering/proposals/wave5-secondary-hardening.md`
- **Verdict:** `VOTE: REJECT`

## Blocking Defects
1. **`rrule` / `chrono-tz` `.with_timezone(&rrule_tz)` panics on `MIN_UTC`/`MAX_UTC` in non-UTC timezones (`recurrence.rs:57, 91-112`, `evaluator.rs:407-410`), plus 260k-year `RRuleSet::all()` spin if `now = MAX_UTC`.** Clamp `rrule` inputs into `[MIN_UTC + 2d, MAX_UTC - 2d]`, short-circuit if `now > DateTime` year 9999 / outside valid range, include `crates/calendar/src/recurrence.rs` in §7 & §11.1, and test `"Asia/Tokyo"` & `"America/New_York"`.
2. **Missed `catchup.rs:33, 35` (`now - Duration::minutes(5)` / `now - Duration::days(30)`) and `recurrence.rs:37` (`naive + Duration::minutes(offset_min)`) panics.** Switch to `checked_sub_signed`/`checked_add_signed` and add `run_catchup_tick(MIN_UTC)` test.
3. **Unconditional `ticker.join()` before `assert!` in `repro_iss002` hangs forever on real deadlock.** Keep `if completed.is_ok() { let _ = ticker.join(); }` or wait briefly on a ticker-done channel with `100ms` timeout before asserting.

## Guardrail
- Compare `s.window_id() == handle.window_id()` in `crates/app/src/gui.rs` instead of assuming `AnyWindowHandle: PartialEq`.
