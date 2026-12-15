# Wave 5 Independent Mutation Spot-Check Report (`ISS-032`..`ISS-034`)

- **Role:** Independent Verification Engineer (non-author)
- **Baseline Commit:** `94c7931`
- **Date (UTC):** `2026-12-15`
- **Protocol:** Recorded pre-mutation `sha256sum` of each target file, applied targeted manual mutants sequentially, executed the corresponding test suite to confirm detection (`EXIT:101`), reverted cleanly, verified byte-identical `sha256sum`, and ran full `./scripts/verify.sh` (`8/8` gates).

## 1. Pre-Mutation & Post-Revert SHA-256 Checksums

| File | Pre-Mutation SHA-256 | Post-Revert SHA-256 | Match |
|---|---|---|---|
| [recurrence.rs](file:///home/davidjackson/companion/crates/calendar/src/recurrence.rs) | `03675fcefb0fd7e504d2eb270ffc394aa4a9e00a7ba6051ca2607120aee34a9b` | `03675fcefb0fd7e504d2eb270ffc394aa4a9e00a7ba6051ca2607120aee34a9b` | EXACT |
| [beacons.rs](file:///home/davidjackson/companion/crates/agents/src/tools/beacons.rs) | `47855ff467bd5ddef1ac79e344515b7d09a150db25b517a0bc3b5de019b25d61` | `47855ff467bd5ddef1ac79e344515b7d09a150db25b517a0bc3b5de019b25d61` | EXACT |

## 2. Mutation Spot-Checks (Sequential)

### Spot Check 1 (`ISS-032` — Non-UTC `safe_rrule_utc` Boundary Guardrail)
- **Target:** [recurrence.rs](file:///home/davidjackson/companion/crates/calendar/src/recurrence.rs#L100-L135) (`expand_rrule_occurrences`)
- **Observation on Sub-Mutation (`window_end` only):**
  - First weakened only `.before(window_end_clamped.with_timezone(&rrule_tz))` to `.before(window_end.with_timezone(&rrule_tz))` while keeping `start_clamped` and `eff_start_clamped` clamped.
  - `cargo test -p companion-calendar --test repro_wave5_panics` **survived** (`EXIT:0`, `3 passed; 0 failed` in `0.02s`), because `rrule` panics when resolving local time on `start_in_tz` / `after` inside `YearInfo`, and the `1970..MAX_UTC` unbounded case returns early at `recurrence.rs:127` before reaching `.before(...)`.
- **Target Mutation (`expand_rrule_occurrences` clamping bypass):**
  - Bypassed `safe_rrule_utc` on `dtstart_utc`, `eff_start`, and `window_end` inside `expand_rrule_occurrences` (`start_clamped = trunc_subsecs(dtstart_utc)`, `eff_start_clamped = trunc_subsecs(eff_start)`, `window_end_clamped = window_end`), leaving `validate_rrule` untouched.
- **Command:** `cargo test -p companion-calendar --test repro_wave5_panics`
- **Result:** **KILLED** (`EXIT:101`, `2 passed; 1 failed` in `0.01s`)
- **Failing Test & Output:** `repro_iss032_non_utc_extreme_bounds_and_catchup_min_utc` panicked at `rrule-0.14.0/src/iter/yearinfo.rs:59:72: No such local time`.
- **Revert Status:** Note that an initial `git checkout -- crates/calendar/src/recurrence.rs` reverted the uncommitted Wave 5 changes to `HEAD` (`94c7931`, hash `5b6d866d...7e1123`), which was immediately caught by the SHA-256 check, restored to the exact Wave 5 implementation, and re-verified against `03675fce...34a9b` both before and after the `expand_rrule_occurrences` mutation.

### Spot Check 2 (`ISS-032` — `BeaconsCreateTool` Upper Expiry Bound)
- **Target:** [beacons.rs](file:///home/davidjackson/companion/crates/agents/src/tools/beacons.rs#L459-L466) (`BeaconsCreateTool::call`)
- **Mutation:** Replaced `!(1..=525_600).contains(&m)` with `m < 1`, removing the `<= 525_600` upper-bound check.
- **Command:** `cargo test -p companion-agents --test repro_wave5_agents`
- **Result:** **KILLED** (`EXIT:101`, `1 passed; 1 failed` in `0.01s`)
- **Failing Test & Output:** `repro_iss032_beacons_create_tool_rejects_out_of_range_expiry` panicked at `crates/agents/tests/repro_wave5_agents.rs:48:14: out-of-range expires_in_minutes must be rejected: BeaconsCreateOutput { id: Some("01a27849-e782-734d-a3f9-26c0f16f1ca8"), created: true }`.
- **Revert Status:** Reverted cleanly via edit and `sha256sum` verified (`47855ff4...b25d61`).

## 3. Post-Revert Cleanliness Verification

- **Mutation Kill Rate:** `2 / 2` (`100%` on `expand_rrule_occurrences` clamping bypass and `BeaconsCreateTool` upper-bound removal; `window_end`-only sub-mutation noted above).
- **Post-Revert Verification:** Ran standalone Wave 5 suites (`repro_wave5_panics` beacons/calendar, `repro_wave5_agents`, `repro_wave5_ui`, `atomic_switch_tests`) and full `./scripts/verify.sh` (`8/8` gates passed in `7m17s`) after all reverts with zero leftover mutations.
