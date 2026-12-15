# Wave 4 Independent Mutation Spot-Check Report (`ISS-026`..`ISS-031`)

- **Role:** Independent Verification Engineer (non-author)
- **Date (UTC):** `2026-12-15`
- **Protocol:** Applied 3 targeted manual mutants **one at a time**, ran the corresponding test suite to confirm detection (`EXIT:101` / `FAILED`), reverted each mutant immediately, verified exact pre-mutation `sha256sum`, and re-ran full `./scripts/verify.sh` (`8/8` gates) after all reverts.

## 1. Pre-Mutation & Post-Revert SHA-256 Checksums

| File | Pre-Mutation SHA-256 | Post-Revert SHA-256 | Match |
|---|---|---|---|
| [state.rs](file:///home/davidjackson/companion/crates/ui/src/chat/state.rs) | `caabffa3db0d9eb42a924ecf1ae64c20cf275f2b6cdbc5c950f639ec0319f014` | `caabffa3db0d9eb42a924ecf1ae64c20cf275f2b6cdbc5c950f639ec0319f014` | EXACT |
| [mod.rs](file:///home/davidjackson/companion/crates/ui/src/markdown/mod.rs) | `844be6241c1cb226a39faa73c451a732086722b96662dbc4c13dd68300594bf4` | `844be6241c1cb226a39faa73c451a732086722b96662dbc4c13dd68300594bf4` | EXACT |
| [repo_calendar.rs](file:///home/davidjackson/companion/crates/storage/src/repo_calendar.rs) | `ea75972169aeb4fa508d1b35a92e8011157e5128f0bd16261f4b70cbb3679057` | `ea75972169aeb4fa508d1b35a92e8011157e5128f0bd16261f4b70cbb3679057` | EXACT |

## 2. Mutation Spot-Checks (Sequential)

### Mutant 1 (`ISS-029` — Banner Error Isolation)
- **Target:** `crates/ui/src/chat/state.rs:134-136`
- **Mutation:** Added `self.action_banner_error = None;` inside `EngineStatus` when `self.engine_state == EngineHealthState::Healthy`.
- **Command:** `cargo test -p companion-ui --test repro_wave4_ui`
- **Result:** **KILLED** (`EXIT:101`, `9 passed; 1 failed` in `0.04s`)
- **Failing Test & Output:** `repro_iss029_engine_healthy_does_not_wipe_unrelated_banner_error` panicked at `crates/ui/tests/repro_wave4_ui.rs:230:5: ISS-029: EngineStatus::Healthy must NOT wipe unrelated action banner_error ('library ingest failed')`.
- **Revert Status:** Reverted cleanly; `sha256sum` verified (`caabffa3...19f014`).

### Mutant 2 (`ISS-030` — Structured Markdown Table Parsing)
- **Target:** `crates/ui/src/markdown/mod.rs:234-278`
- **Mutation:** Removed `Tag::Table`, `Tag::TableHead | Tag::TableRow`, `Tag::TableCell` and matching `TagEnd` arms so table events fell through to `_ => {}`.
- **Command:** `cargo test -p companion-ui --test repro_wave4_ui`
- **Result:** **KILLED** (`EXIT:101`, `9 passed; 1 failed` in `0.04s`)
- **Failing Test & Output:** `repro_iss030_markdown_tables_preserve_structure` panicked at `crates/ui/tests/repro_wave4_ui.rs:388:5: ISS-030: markdown table must not mash cells into 'NameValueFoo42': [Paragraph("NameValueFoo42")]`.
- **Revert Status:** Reverted cleanly; `sha256sum` verified (`844be624...594bf4`).

### Mutant 3 (`ISS-028` — Routine Deletion FK Nullification)
- **Target:** `crates/storage/src/repo_calendar.rs:229-246`
- **Mutation:** Omitted `UPDATE calendar_events SET routine_id = NULL WHERE routine_id = ?1` and `UPDATE tasks SET routine_id = NULL WHERE routine_id = ?1` inside `CalendarRepository::delete_routine`.
- **Command:** `cargo test -p companion --test acceptance_wave4_app`
- **Result:** **KILLED** (`EXIT:101`, `2 passed; 1 failed` in `0.05s`)
- **Failing Test & Output:** `iss028_calendar_delete_routine_unlinks_items_and_set_routine_active_toggles` panicked at `crates/app/tests/acceptance_wave4_app.rs:121:5: assertion failed: events.iter().all(|e| e.routine_id.is_none())`.
- **Revert Status:** Reverted cleanly; `sha256sum` verified (`ea759721...679057`).

## 3. Post-Revert Cleanliness Verification

- **Mutation Kill Rate:** `3 / 3` (`100%`)
- **Post-Revert `./scripts/verify.sh`:** Executed after all reverts and report creation; passed **8/8 gates** (`ALL 8 VERIFICATION GATES PASSED.`) with zero stray edits or leftover mutations.
