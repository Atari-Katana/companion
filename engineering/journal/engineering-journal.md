# Engineering Journal (Append-Only)

## 2026-12-15 — Phase 0 Initialization
- Established V6 closed-loop governance and persistent directory under `engineering/`.
- Key observation from initial baseline: all 8 `./scripts/verify.sh` gates pass on `8b60b5a`, yet 31 high-impact E2E defects exist because existing tests either mock happy paths (`Axum` JSON responses without markdown fences/split UTF-8/truncated TCP EOF), skip multi-tick time evolution (1s `EmotionTickSubscriber` + `CircadianModulator` saturation, 10s `LibraryScanner` hash loop), or test `UiEvent` mutations without clicking/typing in the `390px` inspector or `ChatComposer`.
- Important constraint discovered in `scripts/verify.sh` Gate 6: every `.md` file in the entire repository (including `engineering/**/*.md`) must stay `<= 500` lines. Proposals and reviews will be scoped per wave to stay well under 500 lines.

## 2026-12-15 — Wave 1 Closure
- Lesson: Adversarial dual review caught 4 subtle concurrency/SQLite/tokenizer defects at the proposal stage (before a single production line changed): apostrophe-splitting breaking `"don't"`, `BEGIN DEFERRED` lock upgrades in `insert_message`, `raw_sql("BEGIN IMMEDIATE")` pool leaks, `tick_seq` TOCTOU rewind, and `active_conv_slot` pre-validation mutation in `commands.rs`.
- All 3 manual mutation spot-checks (`ISS-001`, `ISS-004`, `ISS-008`) failed immediately on the new regression tests, confirming causal test sensitivity.

## 2026-12-15 — Wave 2 Closure
- Lesson: Post-Implementation Dual Review (Section 17) caught a genuine behavioral regression that bypassed existing tests: making `LibraryRepository::mark_ingested` refuse `Declined` unconditionally broke `allow_declined_override = true` (`"Override & Ingest"`). Splitting `mark_ingested_with_override` + adding `accept_iss018_declined_override_and_new_file_touch_dedup` resolved it cleanly.

## 2026-12-15 — Wave 3 Closure
- Observation from Wave 3 verification: `repro_iss002_self_switch_does_not_deadlock_under_tick_contention` hit a transient 2s CPU-contention timeout once under parallel `--tests` load (passing immediately on re-run). Flagged for Wave 5 Secondary Discovery (check whether test timeout margin should be raised or contention tightened).

## 2026-12-15 — Wave 4 Closure
- Lesson: Adversarial Post-Implementation Review caught a multi-byte UTF-8 panic in `parse_schedule_when` (`split_at(rest.len() - 1)`) on inputs like `"+é"` or `"+1⏰"`. Replacing byte arithmetic with `char_indices().next_back()` eliminated the crash.
- All 31 initial issues (`ISS-001`..`ISS-031`) are now resolved and verified; proceeding to Wave 5 (Dependency Audit, Post-Fix Benchmarks, Secondary Discovery incl. the transient 2s `repro_iss002` timeout, and Final Adversarial Certification).

## 2026-12-15 — Wave 5 Secondary Discovery & Hardening
- Lesson: Continuous Secondary Discovery (Section 21) caught two non-obvious classes of defects even after 31 initial issues were fixed: (1) unbounded `chrono::Duration`/`DateTime` & non-UTC `rrule::Tz` boundary panics (`ISS-032`), and (2) GPUI `RefCell` borrows held across window lifecycle callbacks (`ISS-033`).
- Both permanent reviewers independently caught the exact same R1 proposal flaws in `wave5-secondary-hardening.md`: `catchup.rs:33,35` underflow, non-UTC `rrule::Tz` `MIN_UTC`/`MAX_UTC` panic + 260k-year `RRuleSet::all` spin, and unconditional `ticker.join()` hanging `repro_iss002` on a real deadlock!
- All 34 issues (`ISS-001`..`ISS-034`) are resolved and verified (`202` workspace tests, 8/8 `verify.sh` gates); committing Wave 5 fixes before launching independent Final Adversarial Certification (Section 22).
