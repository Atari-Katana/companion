# Implementation Change History (Append-Only)

- **Baseline (`8b60b5a`):** Clean working tree prior to V6 remediation waves.
- **Wave 1 (`ISS-001`..`ISS-009`):** Fixed SQLite `INSERT OR REPLACE` FK cascades (`repo_calendar.rs`), `switch_persona` re-entrant `RwLock` deadlock & cross-persona isolation (`manager.rs`, `repo_chat.rs`, `commands.rs`), `delete_persona` stale-snapshot chat wipe & write-first cleanup (`repo_persona.rs`), 1Hz circadian PAD saturation & snapshot/mapper/prose (`emotion/`), `config.rs` path guard, `HeartbeatService` integer tick scheduling & shutdown drain (`scheduler.rs`, `runtime.rs`), `ProgressService` `EntriesState` lock hysteresis & cancel behavior (`service.rs`), and `VerifyRepository`/`LibraryRepository` fixes (`repo_verify.rs`, `repo_library.rs`).
