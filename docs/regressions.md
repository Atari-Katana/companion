# Regression Ledger

Every regression encountered during development, testing, or verification is logged here per Section 5.3 of the directive:

> Reproduce -> Preserve/Add Regression Test -> Fix Root Cause -> Refactor -> Run full `scripts/verify.sh` -> Log Entry.

Never delete or weaken a valid test to make a build green.

---

## Recorded Incidents

### REG-001: Concurrent Library Scan Overwriting Declined Status
- **Date / Commit:** 2026-12-14 / workspace pre-Phase-4-gate
- **Phase / Subsystem:** Phase 3 / `crates/library` & `crates/storage`
- **Symptom & Failed Check:** `cargo test --workspace --tests` inside `./scripts/verify.sh` failed intermittently in `crates/app/tests/e2e_phase3.rs` (`assertion failed: saw_declined`).
- **Root Cause:** `LibraryScanSubscriber` and `UiCommand::ScanLibraryNow` invoked `LibraryScanner::scan_once()` concurrently without an operation mutex. An in-flight scan holding a stale pre-decline snapshot called `LibraryRepository::upsert_file`, whose `ON CONFLICT(rel_path) DO UPDATE` overwrote `status = 'declined'` back to `'new'`.
- **Regression Test Added:** `library_tests::concurrent_scan_cannot_clobber_declined_file`
- **Fix & Prevention:** Serialized `scan_once`, `defer_file`, and `decline_file` with an async `tokio::sync::Mutex<()>` inside `LibraryService`/`LibraryScanner`, re-checked existing row status right before upsert, and added `WHERE library_files.status != 'declined'` to SQLite `upsert_file`.
- **Verification:** `./scripts/verify.sh` pass confirmed below.

### REG-002: Default Tools Mode Bypassed SSE Streaming & Mid-Stream Cancellation
- **Date / Commit:** 2026-12-14 / pre-Phase-5-gate
- **Phase / Subsystem:** Phase 5 / `crates/app` (`runtime.rs`, `turn_runner.rs`) & `crates/ui`
- **Symptom & Failed Check:** `cargo test --workspace --tests` inside `./scripts/verify.sh` failed in `crates/app/tests/e2e_lifecycle.rs::full_e2e_stream_cancel_heartbeat_and_restart_persistence` (`assertion failed: finished`).
- **Root Cause:** `tools_enabled` was initialized to `true` at `AppRuntime::start`, routing every ordinary chat turn through Rig's non-streaming `runner.run()` path instead of `run_streaming_turn`, breaking SSE token streaming (`text/event-stream`), `<think>` reasoning separation, and mid-stream partial preservation.
- **Regression Test Added:** Preserved `e2e_lifecycle::full_e2e_stream_cancel_heartbeat_and_restart_persistence` unmodified alongside `e2e_phase5_agents::phase5_rig_agent_executes_tools_updates_ui_and_survives_restart`.
- **Fix & Prevention:** Aligned `tools_enabled` default to `false` (explicit `"Tools: OFF"` -> `"Tools: ON"` opt-in toggle matching `"Verify: OFF"`), emitted `UiEvent::ToolsSettingChanged(false)` at hydration, and had `e2e_phase5_agents` toggle `SetToolsEnabled(true)` explicitly.
- **Verification:** Full `./scripts/verify.sh` re-run green across all 8 gates.

## Entry Template

```markdown
### REG-NNN: <Short Title>
- **Date / Commit:** YYYY-MM-DD / `<sha>`
- **Phase / Subsystem:** Phase X / `crates/<name>`
- **Symptom & Failed Check:** Exact test or gate output
- **Root Cause:** Concrete technical explanation
- **Regression Test Added:** `<crate>::tests::<test_name>`
- **Fix & Prevention:** What changed and invariant added
- **Verification:** `scripts/verify.sh` pass confirmed
```
