# Coding Specialist Review — Wave 1 Proposals (Round 1)

- **Reviewer:** `coding-specialist` (`a4f91da2-f562-44a4-b1f6-42e0e5ea7f16`)
- **Timestamp:** 2026-12-15T02:10:11Z
- **Proposals Reviewed:** `wave1-storage-persona-emotion.md` (rev 1), `wave1-core-hb-progress.md` (rev 1)
- **Verdict:** `VOTE: APPROVE` (with 6 mandatory Stage B guardrails)

## Summary of Findings & Guardrails
1. **DAG & Invariants:** Zero new dependencies; unidirectional DAG, `#![forbid(unsafe_code)]`, `#![deny(missing_docs)]`, and `<=500` line limits preserved (`repo_calendar.rs` currently 407 lines — keep compact).
2. **Contract precision (`ISS-001`):** `calendar/src/service.rs` is outside §16 Permitted Modifications and needs no edits.
3. **`ISS-004` (`DriftParams` & `MEMORY_CUES`):** Verify `atrium_emotion::DriftParams` fields at compile time; preserve multi-word `MEMORY_CUES` (`"back then"`, `"used to"`, `"last time"`).
4. **`ISS-005` (`PersonaRepository::delete_persona` & `dirty_seq`):** Never issue raw `BEGIN IMMEDIATE` on `SqlitePool`; start `tx` with write statement (`DELETE ... WHERE id = ?1 AND (SELECT COUNT(*) FROM personas) > 1`) first; increment `dirty_seq` on `tick()`/`tick_with_hour()` too; query `SELECT id` after `upsert_file_canonical` for declined rows.
5. **`ISS-007` (`JoinSet` & inner abort):** Poll `join_set.join_next()` in the `select!` loop to avoid unbounded growth; wrap inner panic-isolation `AbortHandle` in an `AbortOnDrop` guard; update `build_diagnostics` via `latest_tick_seq`; await `heartbeat_handle` in `AppRuntime::shutdown` before emotion flush and `db.close()`.
6. **`ISS-008` (Atomic hysteresis):** Store `window_visible` inside the `entries` Mutex and skip `OperationStatus::Cancelled` in `spawn_monitor`.
