# Programming Bug Expert Review — Wave 1 Proposals (Round 1)

- **Reviewer:** `programming-bug-expert` (`25f8feca-64f8-4c88-9ccf-527dc855c7bd`)
- **Timestamp:** 2026-12-15T02:10:31Z
- **Proposals Reviewed:** `wave1-storage-persona-emotion.md` (rev 1), `wave1-core-hb-progress.md` (rev 1)
- **Verdict:** `VOTE: REJECT`

## Blocking Objections Requiring Material Proposal Revision
1. **`ISS-004` (`mapper.rs`) Contraction & Multi-Word Cue Breakage:** `split(|c: char| !c.is_ascii_alphabetic())` splits `"don't"` into `["don", "t"]`, breaking all contraction negations (`don't`, `didn't`, `isn't`, `wasn't`, `aren't`, `can't`), and single-token matching breaks multi-word `MEMORY_CUES` (`"back then"`, `"used to"`, `"last time"`).
2. **`ISS-003` & `ISS-005` SQLite Lock-Upgrade, Pool Tx, `dirty_seq`, and `commands.rs` Contract Gap:**
   - `ChatRepository::insert_message` adding `SELECT` before `INSERT` inside `BEGIN DEFERRED` causes `SQLITE_BUSY` on WAL read-to-write lock upgrade bypassing `busy_timeout`. Use single write `INSERT ... SELECT ... WHERE EXISTS(...)` or dedicated connection `BEGIN IMMEDIATE`.
   - `PersonaRepository::delete_persona` raw `BEGIN IMMEDIATE` on `SqlitePool` risks leaking transactions across pooled connections. Use `pool.begin()` with write-first `DELETE ... WHERE id = ?1 AND (SELECT COUNT(*) FROM personas) > 1`.
   - `flush_active_emotion_if_dirty` MUST mandate `switch_lock` and track `dirty_seq` across `tick()`/`tick_with_hour()`.
   - `crates/app/src/commands.rs:264-268` (`handle_select_conversation`) mutates `active_conv_slot` BEFORE calling `select_conversation`; must be added to §16 Permitted Modifications so `active_conv_slot` updates only on `Ok(updated)`.
3. **`ISS-007` (`scheduler.rs`) TOCTOU `tick_seq` Rewind & Unreaped `JoinSet`:** Subscriber completion reading `AtomicU64` before `diag_tx.send(...)` can overwrite newer ticks; must use `diag_tx.send_if_modified` monotonic guard and poll `join_set.join_next()` in main `select!`.
4. **`ISS-008` (`progress/src/service.rs`) `AtomicBool` Race:** Separate `window_visible: AtomicBool` races with `entries` Mutex and `snap_tx.send`; must live inside `entries` Mutex, hold lock across `snap_tx.send`, and skip `OperationStatus::Cancelled` in `spawn_monitor`.
5. **Non-blocking checks to include:** `NaN`-safe `decay_rate`, `DriftParams` API check, `upsert_file_canonical` fallback `SELECT`, and missing acceptance tests (`delete_event/task` unlink, `update_message_completion`, legacy snapshot JSON, contraction negation, 2-persona delete race, corrupt snapshot fallback, heartbeat shutdown drain/child token, progress 0-wakeup hidden check).
