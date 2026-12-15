# Programming Bug Expert Review — Wave 1 Proposals (Round 2)

- **Reviewer:** `programming-bug-expert` (`25f8feca-64f8-4c88-9ccf-527dc855c7bd`)
- **Timestamp:** 2026-12-15T02:13:34Z
- **Proposals Reviewed:** `wave1-storage-persona-emotion.md` (rev 2), `wave1-core-hb-progress.md` (rev 2)
- **Verdict:** `VOTE: APPROVE`

All 4 Round 1 blocking objections and 3 non-blocking edge cases verified resolved:
1. `ISS-004` mapper preserves internal apostrophes (`don't`, `didn't`, etc.) and multi-word `MEMORY_CUES`; `decay_rate` `.is_finite()` sanitized.
2. `ISS-003`/`ISS-005` write-first SQLite transactions eliminate `SQLITE_BUSY` lock-upgrade & pool leaks; mandatory `switch_lock` + `dirty_seq` across `apply_user_message`/`tick`/`tick_with_hour`; `commands.rs` updates `active_conv_slot` only on `Ok(updated)`.
3. `ISS-007` `send_if_modified` monotonic `tick_seq` + `JoinSet` reaping + `AbortOnDrop` + `AppRuntime::shutdown` join before `flush_active_emotion_if_dirty()`/`db.close()`.
4. `ISS-008` `window_visible` inside `entries` Mutex + `Cancelled` exclusion in `spawn_monitor`.
5. §14 acceptance tests cover all missing edge cases.
