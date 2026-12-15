# Wave 1 Independent Mutation Spot-Check Report (`ISS-001`..`ISS-009`)

- **Role:** Independent Verification Engineer (Sections 14 & 15)
- **Date (UTC):** `2026-12-15`
- **Method:** One-at-a-time manual mutation of fixed production paths, execution of the corresponding regression binary, confirmation of test failure (`KILLED`), immediate surgical revert preserving Wave 1 fixes, SHA-256 byte-for-byte restoration verification, and full `./scripts/verify.sh` re-run.

---

## 1. Pre-Mutation & Post-Revert SHA-256 Checksums

| File | Pre-Mutation SHA-256 | Post-Revert SHA-256 | Status |
|---|---|---|---|
| [repo_calendar.rs](file:///home/davidjackson/companion/crates/storage/src/repo_calendar.rs) | `9d4f266585cc3a0a3732f92293b99e84cd1d5385ec6f9e8a0b59eeeeb64f2830` | `9d4f266585cc3a0a3732f92293b99e84cd1d5385ec6f9e8a0b59eeeeb64f2830` | **EXACT MATCH** |
| [session.rs](file:///home/davidjackson/companion/crates/emotion/src/session.rs) | `2219cb98932058d5f742a17b5dd52c18dd07f479a195fda6db30d99107314f79` | `2219cb98932058d5f742a17b5dd52c18dd07f479a195fda6db30d99107314f79` | **EXACT MATCH** |
| [service.rs](file:///home/davidjackson/companion/crates/progress/src/service.rs) | `d089ca4dbc06e9d19b0ac16c1110fcfa825e40dc52e28211c35279ed05291e6f` | `d089ca4dbc06e9d19b0ac16c1110fcfa825e40dc52e28211c35279ed05291e6f` | **EXACT MATCH** |

---

## 2. Spot-Check Results

### Spot-Check 1 — `ISS-001`: Re-introduce `INSERT OR REPLACE` in `insert_task_tx`
- **Target:** [repo_calendar.rs](file:///home/davidjackson/companion/crates/storage/src/repo_calendar.rs#L423-L454)
- **Mutant Injected:** Replaced `INSERT INTO tasks ... ON CONFLICT(id) DO UPDATE SET ...` with `INSERT OR REPLACE INTO tasks (...) VALUES (...)`.
- **Command:** `cargo test -p companion-storage --test repro_wave1_tests`
- **Observed Result (`EXIT:101`):** `7 passed; 1 failed`
  - **KILLED by:** `repro_iss001_upsert_task_preserves_reminders_deps_and_subtasks`
  - **Failure Output:**
    ```text
    thread 'repro_iss001_upsert_task_preserves_reminders_deps_and_subtasks' (82110) panicked at crates/storage/tests/repro_wave1_tests.rs:61:5:
    upsert_task cascade-deleted task reminder
    ```
- **Outcome:** **KILLED** — immediately reverted and SHA-256 confirmed identical (`9d4f2665...`).

### Spot-Check 2 — `ISS-004`: Re-attach `CircadianModulator::default()` in `PersonaEmotionSession::new`
- **Target:** [session.rs](file:///home/davidjackson/companion/crates/emotion/src/session.rs#L111-L148)
- **Mutant Injected:** Imported `CircadianModulator` and appended `.with_circadian(CircadianModulator::default())` to `EmotionEngine::new(...)`.
- **Command:** `cargo test -p companion-emotion --test repro_emotion_tests`
- **Observed Result (`EXIT:101`):** `4 passed; 1 failed`
  - **KILLED by:** `repro_iss004_30_ticks_do_not_saturate_pad_from_baseline`
  - **Failure Output:**
    ```text
    thread 'repro_iss004_30_ticks_do_not_saturate_pad_from_baseline' (82519) panicked at crates/emotion/tests/repro_emotion_tests.rs:16:5:
    30 idle ticks saturated/drifted PAD far from baseline [0,0,0]: pad=[-0.5130419, -1.0, -0.22334962]
    ```
- **Outcome:** **KILLED** — immediately reverted and SHA-256 confirmed identical (`2219cb98...`).

### Spot-Check 3 — `ISS-008`: Remove `!entry.record.cancellable` guard in `ProgressService::cancel`
- **Target:** [service.rs](file:///home/davidjackson/companion/crates/progress/src/service.rs#L145-L159)
- **Mutant Injected:** Removed `if !entry.record.cancellable { return false; }` inside `ProgressService::cancel`.
- **Command:** `cargo test -p companion-progress --test progress_tests`
- **Observed Result (`EXIT:101`):** `6 passed; 1 failed`
  - **KILLED by:** `repro_iss008_cancel_respects_cancellable_false`
  - **Failure Output:**
    ```text
    thread 'repro_iss008_cancel_respects_cancellable_false' (82998) panicked at crates/progress/tests/progress_tests.rs:96:5:
    cancel() must return false for cancellable=false operation
    ```
- **Outcome:** **KILLED** — immediately reverted and SHA-256 confirmed identical (`d089ca4d...`).

---

## 3. Clean Revert & Post-Revert Gate Confirmation

- **Mutation Kill Rate:** `3 / 3` (`100%`)
- **Stray Mutations Remaining:** `0` (`git status` and SHA-256 checksums confirm clean state)
- **Post-Revert Full Verification (`./scripts/verify.sh`):** Executed after all reverts and report creation — **8/8 gates passed (`EXIT:0`)**.
