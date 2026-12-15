# Wave 5 Independent Regression & Differential Verification Report (`ISS-032`..`ISS-034`)

- **Role:** Independent Verification Engineer (non-author)
- **Baseline Commit:** `94c7931` (`main` prior to Wave 5 changes)
- **Compared Against:** Working tree post-Wave 5 implementation (`git diff 94c7931 -- crates/`)
- **Date (UTC):** `2026-12-15`
- **Proposal Audited:** [wave5-secondary-hardening.md](file:///home/davidjackson/companion/engineering/proposals/wave5-secondary-hardening.md) (Revision 2 & §11.1 Implementation Contract)

## 1. Pre-Fix Failure vs. Post-Fix Pass

- **Pre-fix baseline (`94c7931`):** Recorded in [reproduction/wave5.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave5.md):
  - `companion-beacons` (`repro_wave5_panics`): `0 passed; 2 failed` (`EXIT:101`; `TimeDelta::minutes out of bounds` and `'DateTime + TimeDelta' overflowed`).
  - `companion-calendar` (`repro_wave5_panics`): `0 passed; 2 failed` (`EXIT:101`; `'DateTime - TimeDelta' overflowed` and `TimeDelta::minutes out of bounds`).
  - `ISS-033`: confirmed via source inspection (`crates/app/src/gui.rs:85-128`, `crates/persona/src/manager.rs:364-365`).
  - `ISS-034`: `atomic_switch_tests::repro_iss002_self_switch_does_not_deadlock_under_tick_contention` observed flaking `>2.0s` 3 times under parallel `cargo test --workspace --tests`.
- **Post-fix standalone runs (post-revert):**
  - `cargo test -p companion-beacons --test repro_wave5_panics`: `3 passed; 0 failed` (`0.01s`)
  - `cargo test -p companion-calendar --test repro_wave5_panics`: `3 passed; 0 failed` (`0.02s`)
  - `cargo test -p companion-agents --test repro_wave5_agents`: `2 passed; 0 failed` (`0.01s`)
  - `cargo test -p companion-ui --test repro_wave5_ui`: `1 passed; 0 failed` (`0.00s`)
  - `cargo test -p companion-persona --test atomic_switch_tests`: `7 passed; 0 failed` (`0.51s` standalone; `0.23s` inside parallel `./scripts/verify.sh`)

## 2. §11.1 Implementation Contract & Guardrail Audit

| Contract / Guardrail Check | Observed Result | Evidence |
|---|---|---|
| Only §7 source files & authorized test crates modified | PASS | `git diff --stat` modifies only the 12 §7 Rust files + 4 new test files in `crates/{agents,beacons,calendar,ui}/tests/` + governance/verification docs |
| `Cargo.toml` / `Cargo.lock` untouched | PASS (`0` diff) | `git status --short -- '*Cargo.toml' '*Cargo.lock'` and `git diff '*Cargo.toml' '*Cargo.lock'` returned empty |
| Zero production `unwrap` / `todo!` / `unimplemented!` added | PASS | `git diff -- crates/` shows zero `.unwrap(`, `todo!(`, or `unimplemented!(` (`./scripts/verify.sh` gate `[7/8]` passed) |
| All modified & new files `<= 500` lines | PASS | `wc -l` max modified/new Rust file is `496` ([beacons.rs](file:///home/davidjackson/companion/crates/agents/src/tools/beacons.rs)); `engine.rs` `485`, `evaluator.rs` `450`, `manager.rs` `420`, `scanner.rs` `416`, `service.rs` `405`, `settings.rs` `337`, `editors.rs` `335`, `atomic_switch_tests.rs` `322`, `catchup.rs` `221`, `gui.rs` `159`, `recurrence.rs` `142`, `repro_wave5_panics.rs` (calendar `158`, beacons `119`), `repro_wave5_agents.rs` `104`, `repro_wave5_ui.rs` `12` |
| `evaluator.rs` pre- & post-clamp + `safe_rrule_utc` guardrails | PASS | [evaluator.rs](file:///home/davidjackson/companion/crates/beacons/src/evaluator.rs#L369-L449): checks `win_start > win_end` (`L412`) BEFORE clamping AND `win_start_clamped > win_end_clamped \|\| (win_start_clamped - start_clamped).num_days() > 3_650_000` (`L418-L420`) AFTER `safe_rrule_utc` clamping (`[MIN_UTC+2d, MAX_UTC-2d]`) prior to `.with_timezone(&rrule_tz)`; `checked_add_signed` for `ends_at` (`L440-L442`) |
| `recurrence.rs` `checked_add_signed` + `safe_rrule_utc` guardrails | PASS | [recurrence.rs](file:///home/davidjackson/companion/crates/calendar/src/recurrence.rs#L19-L135): `resolve_local_datetime` uses `checked_add_signed` (`L43`); `validate_rrule` and `expand_rrule_occurrences` apply `safe_rrule_utc` before `.with_timezone(&rrule_tz)`; `expand_rrule_occurrences` checks `eff_start > window_end` (`L102`), `eff_start_clamped > window_end_clamped` (`L107`), and `(eff_start_clamped - start_clamped).num_days() > 3_650_000` (`L127`) |
| `gui.rs` drops `RefCell` borrows before GPUI callbacks & uses `window_id()` | PASS | [gui.rs](file:///home/davidjackson/companion/crates/app/src/gui.rs#L83-L147): copies `maybe_handle` / `maybe_existing` and drops `Ref` before `.update(cx, ...)`, re-borrows checking `s.window_id() == handle.window_id()`, drops `Ref` before `cx.open_window`, drops `slot` (`L133`) before `handle.update(... remove_window())`, and drops `borrow_mut().take()` before `remove_window()` (`L140-L144`) |
| `manager.rs` single `inspector_view()` call | PASS | [manager.rs](file:///home/davidjackson/companion/crates/persona/src/manager.rs#L461-L473): computes `let emotion_inspector = session.emotion.inspector_view();` once and clones `emotion_inspector.prompt_prose` |
| `atomic_switch_tests.rs` runtime outside timeout + conditional `ticker.join()` | PASS | [atomic_switch_tests.rs](file:///home/davidjackson/companion/crates/persona/tests/atomic_switch_tests.rs#L124-L157): builds `tokio::runtime` before spawning threads/timer, keeps `500` `switch_persona(active_id)` calls + `tick_active_emotion()`, uses `Duration::from_secs(10)`, sets `stop.store(true, Ordering::Release)` and `if completed.is_ok() { let _ = ticker.join(); }` before `assert!(completed.is_ok(), ...)` |

## 3. Differential Behavior Verification (`94c7931` -> Working Tree)

| Delta | Area / Files | Classification | Rationale |
|---|---|---|---|
| `BeaconsSnoozeTool` `TimeDelta::try_minutes(clamp(1, 7d))` + `checked_add_signed`; `BeaconsCreateTool` `expires_in_minutes` `1..=525_600` rejection | `crates/agents/src/tools/beacons.rs`, `tests/repro_wave5_agents.rs` | `INTENDED` | Eliminates `Duration::minutes` panic on snooze and rejects out-of-range expiry with `InvalidArgs` (`ISS-032`) |
| `BeaconService::create_custom` `TimeDelta::try_minutes(clamp(1, 525_600))` + `checked_add_signed(..., MAX_UTC)` | `crates/beacons/src/engine.rs`, `tests/repro_wave5_panics.rs` | `INTENDED` | Prevents panic on extreme `expires_in_minutes` (`ISS-032`) |
| `expand_upcoming_event_windows` checked arithmetic + `safe_rrule_utc` + pre/post-clamp range & 10k-year span guard | `crates/beacons/src/evaluator.rs`, `tests/repro_wave5_panics.rs` | `INTENDED` | Eliminates `MIN_UTC`/`MAX_UTC` arithmetic panics, non-UTC `rrule` local-time panics, and unbounded spin (`ISS-032`) |
| `resolve_local_datetime` checked add; `validate_rrule` & `expand_rrule_occurrences` `safe_rrule_utc` + range/span guards | `crates/calendar/src/recurrence.rs`, `tests/repro_wave5_panics.rs` | `INTENDED` | Eliminates `NaiveDateTime` DST overflow and `rrule` non-UTC boundary panics (`ISS-032`) |
| `create_routine` `duration_minutes.clamp(5, 10_080)`; `list_events_in_window` checked window arithmetic | `crates/calendar/src/service.rs`, `tests/repro_wave5_panics.rs` | `INTENDED` | Eliminates `MIN_UTC`/`MAX_UTC` window panics and invalid routine durations (`ISS-032`) |
| `run_catchup_tick`, `materialize_single`, `format_upcoming_schedule` checked arithmetic & bounded durations/horizons | `crates/calendar/src/catchup.rs`, `tests/repro_wave5_panics.rs` | `INTENDED` | Eliminates panics at `MIN_UTC` catchup, extreme routine duration, and extreme horizon (`ISS-032`) |
| `defer_until` `TimeDelta::try_hours(clamp(1, 8_760))` + `checked_add_signed(..., MAX_UTC)` | `crates/library/src/scanner.rs` | `INTENDED` | Prevents panic on extreme deferral hours (`ISS-032`) |
| `build_create_event_cmd`, `build_create_task_cmd`, `parse_schedule_when` `checked_add_signed` returning `Err(...)` | `crates/ui/src/calendar/editors.rs`, `tests/repro_wave5_ui.rs` | `INTENDED` | Surfaces overflow as clean `Err` instead of UI panic near `MAX_UTC` (`ISS-032`) |
| `cooldown_secs.saturating_add(60).min(86_400)` | `crates/ui/src/beacons/settings.rs` | `INTENDED` | Prevents `u32` overflow on corrupted high cooldown settings (`ISS-032`) |
| Drop `RefCell` borrows before GPUI `update` / `open_window` / `remove_window` + `window_id()` comparison | `crates/app/src/gui.rs` | `INTENDED` | Eliminates `BorrowMutError` re-entrancy hazard with `on_window_closed` (`ISS-033`) |
| Single `session.emotion.inspector_view()` call in `snapshot_from_session` | `crates/persona/src/manager.rs` | `INTENDED` | Removes duplicate `to_prompt_prose()` computation under `active` lock (`ISS-033`) |
| Build Tokio runtime before worker/timer, `10s` timeout, conditional `ticker.join()` before `assert!` | `crates/persona/tests/atomic_switch_tests.rs` | `INTENDED` | Removes CI runtime-init noise from contention deadline while preserving 500-iteration deadlock detection (`ISS-034`) |

Zero `UNINTENDED` or `UNKNOWN` behavioral regressions were observed.

## 4. Full `./scripts/verify.sh` Verification (Post-Revert)

Executed `./scripts/verify.sh` after all fixes and after reverting all manual mutation spot-checks (`Duration: 7m17s`, `Command exited with code 0`):
- `[1/8] cargo fmt --all -- --check`: PASS
- `[2/8] cargo clippy --workspace --all-targets --all-features -- -D warnings`: PASS
- `[3/8] cargo test --workspace --lib`: PASS (`19 passed; 0 failed` across 16 crate lib targets)
- `[4/8] cargo test --workspace --tests`: PASS (`183 passed; 0 failed` across 60 test binaries / 16 workspace crates)
- `[5/8] RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps`: PASS (`2m 01s`)
- `[6/8] File-size gate (<= 500 lines for .rs, .md, .toml, .sh)`: PASS
- `[7/8] Placeholder gate (zero stubs/TODO/FIXME in production code)`: PASS
- `[8/8] cargo build --workspace --all-targets`: PASS (`40.03s`)
