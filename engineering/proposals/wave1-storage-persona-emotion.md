# Wave 1 Proposal & Implementation Contract: Storage, Persona & Emotion (`ISS-001`..`ISS-005`, `ISS-009`)

## 1. Issue IDs & Metadata
| ID | Wave | Sev | Priority | Confidence | Subsystem |
|---|---|---|---|---|---|
| `ISS-001` | W1 | CRIT | P0 | CONFIRMED | `storage` |
| `ISS-002` | W1 | CRIT | P0 | CONFIRMED | `persona` |
| `ISS-003` | W1 | CRIT | P0 | CONFIRMED | `persona` / `storage` / `app` |
| `ISS-004` | W1 | CRIT | P0 | CONFIRMED | `emotion` |
| `ISS-005` | W1 | HIGH | P1 | CONFIRMED | `persona` / `storage` / `app` |
| `ISS-009` | W1 | MED | P2 | CONFIRMED | `storage` |

Companion proposal: [wave1-core-hb-progress.md](file:///home/davidjackson/companion/engineering/proposals/wave1-core-hb-progress.md).
Pre-fix reproduction log: [wave1.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave1.md).

## 2. Executive Summary & Scope
Fixes six foundational data-integrity, concurrency, isolation, and affective-engine defects across `companion-storage`, `companion-persona`, `companion-emotion`, and `crates/app` (`commands.rs`) without altering the 16-crate unidirectional DAG or breaking existing public APIs.

## 3. Root Cause Analysis (RCA)
- **`ISS-001`**: `insert_event_tx`, `insert_task_tx`, `upsert_routine`, and `upsert_reminder` in `crates/storage/src/repo_calendar.rs` use `INSERT OR REPLACE`. With `PRAGMA foreign_keys = ON` (`pool.rs:77,91`), SQLite executes `REPLACE` as `DELETE` + `INSERT`, firing `ON DELETE CASCADE` on `reminders` (`004_phase4_calendar.sql:70-71`), `task_dependencies(depends_on_task_id)` (`L39`), `routine_materializations` (`L60`), and `ON DELETE SET NULL` on `tasks(parent_task_id)` (`L27`). `upsert_task` uses `INSERT OR IGNORE INTO task_dependencies` (`L87`), swallowing `CHECK (task_id != depends_on_task_id)` self-dependency violations (`L41`), and `delete_event`/`delete_task` leave dangling `linked_task_id`/`linked_event_id` references.
- **`ISS-002`**: `PersonaManager::switch_persona` (`crates/persona/src/manager.rs:158-161`) holds `self.active.read()` while calling `self.active_snapshot()` (`L101`), re-acquiring `self.active.read()`. Under Linux glibc `pthread_rwlock` (writer-preferring), a concurrent `self.active.write()` (`EmotionTickSubscriber`) deadlocks both threads.
- **`ISS-003`**: `PersonaManager::select_conversation` (`manager.rs:232-256`) never verifies `conversation_id` ownership against active `pid` and lacks `switch_lock`. `handle_select_conversation` (`crates/app/src/commands.rs:265-267`) mutates `active_conv_slot` *before* `select_conversation` validates ownership. `ChatRepository::insert_message` (`repo_chat.rs:194-220`) never checks `conversations.persona_id == msg.persona_id`. `update_message_completion` (`repo_chat.rs:223-254`) updates by `id` without scoping `AND conversation_id = ?` or checking `rows_affected()`.
- **`ISS-004`**: `PersonaEmotionSession::new` (`crates/emotion/src/session.rs:71-89`) attaches `CircadianModulator::default()` (`atrium-emotion` adds `timezone_offset = 8` and up to `+0.12`/`-0.08` offset every 1Hz `tick()`, overpowering `decay_rate = 0.05` and pinning PAD to `±1.0`), initializes `DriftParams` toward `[0,0,0]` instead of `baseline_pad`, and omits `.is_finite()` sanitization on `baseline_pad` and `decay_rate`. `snapshot_json` (`L100-103`) drops `last_direction` and `has_memory_cue`. `map_text_to_affect` (`mapper.rs:72-85`) uses raw `.contains()` (`"unhappy"` matches `"happy"` -> `+0.20`, no negation handling). `project_to_english_prose` (`prompt.rs:48-56`) checks `arousal > 0.45` before `pleasure < -0.35`, giving Anger `"Respond with engaged, alert energy."`.
- **`ISS-005`**: `ActiveSession.messages`/`conversations` (`manager.rs:57-63`) go stale after startup/switch. `delete_persona` (`L206-229`) lacks `switch_lock`, leaves `persona_cursor_{id}` and persona beacons orphaned, and returns stale `active_snapshot()` causing `handle_delete_persona` (`commands.rs:322-337`) to wipe live UI chat. `flush_active_emotion_if_dirty` (`L285-300`) calls `mark_clean()` *before* DB persistence and lacks `switch_lock`. `PersonaRepository::delete_persona` (`repo_persona.rs:168`) uses `BEGIN DEFERRED` with separate `SELECT COUNT(*)` before `DELETE`, allowing concurrent deletes of the last 2 personas to leave 0. `load_session` (`L320`) hard-fails on corrupt snapshot JSON.
- **`ISS-009`**: `VerifyRepository::get_report` (`repo_verify.rs:75-94`) fails with `CorruptData` on `'{}'` backfilled by `003_phase3_library_and_verify.sql:22`. `LibraryRepository::mark_deferred` (`repo_library.rs:154-176`) omits `AND status != 'declined'`; `mark_failed` (`L207-224`) omits `rows_affected()` and `status != 'declined'`; `upsert_file` (`L31-67`) does not expose the canonical `LibraryFileId` on `rel_path` conflict.

## 4. Supporting Evidence
Pre-fix tests in [repro_wave1_tests.rs](file:///home/davidjackson/companion/crates/storage/tests/repro_wave1_tests.rs), [atomic_switch_tests.rs](file:///home/davidjackson/companion/crates/persona/tests/atomic_switch_tests.rs), and [repro_emotion_tests.rs](file:///home/davidjackson/companion/crates/emotion/tests/repro_emotion_tests.rs) fail against baseline `8b60b5a` ([wave1.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave1.md)):
- `ISS-001`: `upsert_task`, `upsert_event`, `upsert_routine` delete child rows; `upsert_task` returns `Ok(())` on `dependencies = [self_id]`.
- `ISS-002`: `repro_iss002_self_switch_does_not_deadlock_under_tick_contention` times out in 2s.
- `ISS-003`: `select_conversation(conv_a)` succeeds under Persona B; `insert_message` writes Persona B message into `conv_a`.
- `ISS-004`: 30 ticks of `tick()` yield `pad=[-0.488, -1.0, -0.198]`; snapshot loses `UserDirected`; `"I am unhappy"` yields `+0.2`; Anger prose emits `"Respond with engaged, alert energy."`.
- `ISS-005`: `delete_persona(p_b)` returns `0` messages after a turn; `flush_active_emotion_if_dirty()` after DB close returns `Ok(false)` on second call.
- `ISS-009`: `get_report` returns `Err(CorruptData)` on `'{}'`; `mark_deferred` overwrites `Declined` to `Deferred`.

## 5. Existing Behavior vs. Desired Behavior
| Issue | Existing Behavior | Desired Behavior |
|---|---|---|
| `ISS-001` | `INSERT OR REPLACE` cascades deletes; `INSERT OR IGNORE` hides self-dep; delete leaves dangling links | `ON CONFLICT(id) DO UPDATE`; explicit `INSERT` on `task_dependencies`; delete unlinks counterpart |
| `ISS-002` | `switch_persona(active_id)` calls `active_snapshot()` while holding `active.read()` | Constructs snapshot directly from single held lock without re-acquiring `active.read()` |
| `ISS-003` | Cross-persona `select_conversation`/`insert_message` succeed; `active_conv_slot` mutates pre-check | Ownership enforced in `manager.rs`/`repo_chat.rs`; `active_conv_slot` updates only on `Ok` |
| `ISS-004` | 1Hz circadian saturates PAD; snapshot drops direction/cue; substring match; Anger -> alert energy | Bounded/zero 1Hz saturation around sanitized `baseline_pad`/`decay_rate`; v2 envelope; apostrophe-aware tokens + negation + phrases; valence-first prose |
| `ISS-005` | Stale `ActiveSession` wipes chat; lockless delete/flush; premature `mark_clean`; `BEGIN DEFERRED`; hard-fail corrupt JSON | `switch_lock` on delete/flush; SQLite reload; `dirty_seq` post-commit `mark_clean`; write-first atomic delete + cursor/beacon purge; corrupt JSON fallback |
| `ISS-009` | `get_report` fails on `'{}'`; `mark_deferred` overwrites `Declined`; `upsert_file` drops DB `id` | `get_report` returns `Ok(None)` on `'{}'`; `status != 'declined'` guard; `upsert_file_canonical` returns canonical `id` |

## 6. Proposed Technical Correction
1. **`ISS-001` (`crates/storage/src/repo_calendar.rs` — keep `<= 500` lines)**:
   - Rewrite `insert_event_tx`, `insert_task_tx`, `upsert_routine`, and `upsert_reminder` to use `INSERT INTO ... VALUES (...) ON CONFLICT(id) DO UPDATE SET ...` (excluding `created_at` on conflict).
   - In `upsert_task`: explicitly reject `task.dependencies.contains(&task.id)` with `StorageError::InvalidOperation`, deduplicate `task.dependencies`, and use plain `INSERT INTO task_dependencies (task_id, depends_on_task_id) VALUES (?1, ?2)` (never `INSERT OR IGNORE`) so SQLite FK/CHECK errors propagate.
   - In `delete_event(id)` and `delete_task(id)`: inside a single transaction, clear counterpart `tasks.linked_event_id = NULL` (or `calendar_events.linked_task_id = NULL`) before `DELETE`.
2. **`ISS-002` (`crates/persona/src/manager.rs`)**:
   - Factor `snapshot_from_session(act: &ActiveSession) -> ActivePersonaSnapshot`. In `switch_persona`, when `act.persona.id == target_id`, return `Ok(snapshot_from_session(&act))` directly while holding the single `read()` guard (never re-calling `self.active_snapshot()`).
3. **`ISS-003` (`crates/persona/src/manager.rs`, `crates/storage/src/repo_chat.rs`, `crates/app/src/commands.rs`)**:
   - In `PersonaManager::select_conversation`: acquire `self.switch_lock.lock().await`; verify `convs.iter().any(|c| c.id == conversation_id)`, returning `Err(PersonaError::Storage(StorageError::InvalidOperation(...)))` otherwise.
   - In `commands.rs::handle_select_conversation`: move `*g = conversation_id` on `ctx.active_conv_slot` strictly inside the `Ok(updated)` arm after `select_conversation` succeeds.
   - In `ChatRepository::insert_message`: do NOT `SELECT` before `INSERT` in `BEGIN DEFERRED`. Execute a single write-first conditional insert inside `tx`:
     `INSERT INTO messages (id, conversation_id, persona_id, role, content, reasoning_content, status, token_count, created_at) SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9 WHERE EXISTS (SELECT 1 FROM conversations WHERE id = ?2 AND persona_id = ?3);`
     If `res.rows_affected() == 0`, return `Err(StorageError::InvalidOperation(...))`.
   - In `ChatRepository::update_message_completion`: scope `WHERE id = ?5 AND conversation_id = ?6;` and error with `StorageError::InvalidOperation` if `rows_affected() == 0`.
4. **`ISS-004` (`crates/emotion/src/{session.rs,mapper.rs,prompt.rs}`)**:
   - In `session.rs`: sanitize `baseline_pad` (`if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 }`) and `decay_rate` (`if decay_rate.is_finite() { decay_rate.clamp(0.0, 1.0) } else { 0.05 }`); configure `DriftParams { volatility: 0.012, mean_reversion: 0.02, baseline: [f64::from(p), f64::from(a), f64::from(d)] }`; remove `.with_circadian(CircadianModulator::default())` from the 1Hz engine so idle ticks oscillate gently around `baseline_pad`.
   - Track monotonic `dirty_seq: u64` on `PersonaEmotionSession`, incrementing whenever `dirty = true` (`apply_user_message`, `tick`, `tick_with_hour`), and add `dirty_seq()` + `mark_clean_if_seq(seq)`.
   - In `snapshot_json` / `restore_from_json`: emit `{ "version": 2, "engine": <EmotionSnapshot>, "last_direction": <enum tag>, "has_memory_cue": bool }` and deserialize both v2 envelopes and legacy raw `atrium_emotion::EmotionSnapshot` JSON.
   - In `mapper.rs`: tokenize preserving internal apostrophes (`split(|c: char| !c.is_ascii_alphabetic() && c != '\'')` followed by `.trim_matches('\'')`) so contractions (`"don't"`, `"didn't"`, `"isn't"`, `"wasn't"`, `"aren't"`, `"can't"`, `"won't"`) and `"not"`/`"no"`/`"never"` act as a 2-token negation window (flipping/attenuating matched keyword valence); include `"unhappy"` in `NEGATIVE_WORDS`; preserve multi-word `MEMORY_CUES` phrase matching (`"back then"`, `"used to"`, `"last time"`, etc.) via normalized lowercase substring/phrase checks.
   - In `prompt.rs`: evaluate `current.pleasure < -0.35` BEFORE `current.arousal > 0.45`; when both hold (e.g., Anger), emit `"Respond calmly, empathetically, and constructively without escalating tension."`; when only `pleasure < -0.35`, emit `"Respond empathetically and thoughtfully without losing clarity."`.
5. **`ISS-005` (`crates/persona/src/manager.rs`, `crates/storage/src/repo_persona.rs`)**:
   - Factor `switch_persona_locked(&self, target_id)` called by `switch_persona` and `delete_persona`.
   - In `PersonaManager::delete_persona`: acquire `self.switch_lock.lock().await`; check `personas.len() > 1`; if `current_id == id`, call `switch_persona_locked(fallback.id)`; call `persona_repo.delete_persona(id)` + `memory.delete_persona_memory(id)`; reload `conversations` and `messages` for the active session from `chat_repo` under `self.active.write()` before returning `active_snapshot()`.
   - In `PersonaManager::flush_active_emotion_if_dirty`: **MANDATORY** `let _guard = self.switch_lock.lock().await;` at entry; read `(pid, json, seq)` under `self.active.read()` without calling `mark_clean()`; call `save_emotion_snapshot(pid, &json).await?`; only on `Ok(_)` acquire `self.active.write()` and call `act.emotion.mark_clean_if_seq(seq)`.
   - In `load_session`: if `restore_from_json` returns `Err`, `tracing::warn!` and reset to baseline `PersonaEmotionSession::new(...)` rather than blocking login/switch.
   - In `PersonaRepository::delete_persona`: use `let mut tx = self.db.pool().begin().await?;` and run `DELETE FROM personas WHERE id = ?1 AND (SELECT COUNT(*) FROM personas) > 1;` as the **very first statement** in `tx` (acquiring write lock immediately without `raw_sql("BEGIN IMMEDIATE")`); if `rows_affected() == 0`, query `COUNT(*)` / `EXISTS` inside `tx` to return `"cannot delete the sole remaining persona"` vs `"persona {id} not found"`. Delete `app_state` (`key = persona_cursor_{id}`) and `attention_beacons` (`scope_key = 'persona:' || id`) inside the same `tx`.
6. **`ISS-009` (`crates/storage/src/{repo_verify.rs,repo_library.rs}`)**:
   - In `VerifyRepository::get_report`: return `Ok(None)` when `raw.trim().is_empty() || raw.trim() == "{}"`.
   - In `LibraryRepository::mark_deferred` & `mark_failed`: add `AND status != 'declined'` and check `rows_affected() == 0` -> `Err(StorageError::InvalidOperation(...))`.
   - Add `LibraryRepository::upsert_file_canonical(&self, rec: &LibraryFileRecord) -> Result<LibraryFileId, StorageError>` (preserving `upsert_file` signature): inside `tx`, run `INSERT ... ON CONFLICT(rel_path) DO UPDATE ... WHERE library_files.status != 'declined'`, then `SELECT id FROM library_files WHERE rel_path = ?1` in the same `tx` and return the canonical `LibraryFileId`.

## 7. Affected Files, Functions & Line References
- `crates/storage/src/repo_calendar.rs`: `insert_event_tx` (`L355-380`), `insert_task_tx` (`L382-407`), `upsert_task` (`L78-96`), `upsert_routine` (`L159-181`), `upsert_reminder` (`L234-248`), `delete_event` (`L69-75`), `delete_task` (`L150-156`).
- `crates/storage/src/repo_chat.rs`: `insert_message` (`L194-220`), `update_message_completion` (`L223-254`).
- `crates/storage/src/repo_persona.rs`: `delete_persona` (`L167-189`).
- `crates/storage/src/repo_verify.rs`: `get_report` (`L75-94`).
- `crates/storage/src/repo_library.rs`: `upsert_file` (`L31-67`), `mark_deferred` (`L154-176`), `mark_failed` (`L207-224`).
- `crates/persona/src/manager.rs`: `switch_persona` (`L152-203`), `delete_persona` (`L206-229`), `select_conversation` (`L232-256`), `flush_active_emotion_if_dirty` (`L285-300`), `load_session` (`L307-347`).
- `crates/emotion/src/session.rs`: `PersonaEmotionSession` (`L60-185`).
- `crates/emotion/src/mapper.rs`: `map_text_to_affect` (`L66-114`).
- `crates/emotion/src/prompt.rs`: `project_to_english_prose` (`L16-61`).
- `crates/app/src/commands.rs`: `handle_select_conversation` (`L264-290`), `handle_delete_persona` (`L322-345`).

## 8. Architectural & Layering Implications
Preserves the strict unidirectional DAG (`docs/architecture.md`): `companion-emotion` stays Layer 0, `companion-storage` stays Layer 1, `companion-persona` stays Layer 2, `companion` stays Layer 4. All files remain `<= 500` lines with `#![deny(missing_docs)]` and `#![forbid(unsafe_code)]`.

## 9. Performance & Resource Implications
- `ON CONFLICT DO UPDATE` avoids SQLite cascade delete/re-insert overhead.
- Single write-first SQL statements in `insert_message` and `PersonaRepository::delete_persona` eliminate extra round-trips and SQLite `BEGIN DEFERRED` lock-upgrade `SQLITE_BUSY` hazards.
- Dropping `CircadianModulator` removes 1Hz `Local::now()` calls; `dirty_seq` eliminates holding locks across `.await`.

## 10. Compatibility & Migration Implications
- Zero SQLite schema migrations needed (`001`..`005` untouched).
- Emotion `restore_from_json` accepts both legacy raw `EmotionSnapshot` JSON and v2 envelopes.

## 11. Regression Risks & Mitigations
- **Risk**: `switch_lock` re-entrancy between `delete_persona` and `switch_persona`. **Mitigation**: Private `switch_persona_locked` assumes lock already held.
- **Risk**: `mapper.rs` apostrophe/token changes breaking existing tests. **Mitigation**: Keep exact word table + negation tests covering contractions and multi-word `MEMORY_CUES`.
- **Risk**: `repo_calendar.rs` exceeding 500 lines (`407` lines currently). **Mitigation**: Keep SQL updates concise or extract pure helpers if approaching 460 lines.

## 12. Alternatives Considered & Rejections
1. **`raw_sql("BEGIN IMMEDIATE")` in `sqlx`**: Rejected because `sqlx::Pool::begin()` manages transaction lifecycle cleanly; putting `DELETE ... WHERE (SELECT COUNT(*) ...)>1` first acquires the SQLite RESERVED lock immediately on statement 1.
2. **Forking `atrium-emotion` for circadian**: Rejected per pinned `Cargo.toml:47`.
3. **Mutating `active_conv_slot` before `select_conversation`**: Rejected; must happen only after ownership verification succeeds.

## 13. Testing Methodology
Unit tests (`emotion/src/{session,mapper,prompt}.rs`) + integration/e2e/concurrency tests (`storage/tests/`, `persona/tests/`, `emotion/tests/`, `calendar/tests/`, `app/tests/`) covering every edge case in §14.

## 14. Acceptance Criteria
1. All pre-fix reproduction tests in `repro_wave1_tests.rs`, `repro_emotion_tests.rs`, and `atomic_switch_tests.rs` pass.
2. Additional regression tests verify: `delete_event`/`delete_task` unlink `linked_task_id`/`linked_event_id`; `update_message_completion` rejects `conversation_id` mismatch; legacy raw `EmotionSnapshot` JSON restores cleanly; `"I don't feel happy"` yields non-positive pleasure while `"back then"`/`"used to"`/`"last time"` set `has_memory_cue`; concurrent 2-persona `delete_persona` race leaves exactly 1 persona; `persona_cursor_{id}` and `persona:{id}` beacons are purged on delete; corrupt snapshot JSON falls back cleanly; `handle_select_conversation` leaves `active_conv_slot` unchanged on error; `upsert_file_canonical` returns existing `LibraryFileId` on declined conflict.
3. `./scripts/verify.sh` passes all 8 gates (`<= 500` lines enforced).

## 15. Rollback Strategy
Self-contained repository and service changes with zero migrations; `git revert` restores baseline cleanly.

## 16. Explicit Implementation Contract
- **Permitted Modifications (Stage B)**: `crates/storage/src/{repo_calendar.rs,repo_chat.rs,repo_persona.rs,repo_verify.rs,repo_library.rs}`, `crates/persona/src/manager.rs`, `crates/emotion/src/{session.rs,mapper.rs,prompt.rs}`, `crates/app/src/commands.rs` (`handle_select_conversation`), and additive tests in `crates/{storage,persona,emotion,calendar,app}/tests/`.
- **Prohibited Modifications**: Do NOT edit migrations `001`..`005`, `Cargo.toml`, `crates/ui/**`, or Wave 2-4 files. Zero files `> 500` lines.
- **Preserved Interfaces**: Public signatures of `CalendarRepository`, `ChatRepository`, `PersonaRepository`, `VerifyRepository`, `LibraryRepository::upsert_file`, `PersonaManager`, and `PersonaEmotionSession` remain backward-compatible; additive `LibraryRepository::upsert_file_canonical` allowed.
- **Tests That Must Pass**: `cargo test -p companion-storage -p companion-persona -p companion-emotion -p companion-calendar -p companion --test e2e_phase2_persona`, plus full `./scripts/verify.sh`.

## 17. Sign-Off Checklist
- [ ] All 6 issues (`ISS-001`..`ISS-005`, `ISS-009`) implemented within Contract
- [ ] All pre-fix reproduction and §14 acceptance tests pass
- [ ] Zero files > 500 lines; `#![deny(missing_docs)]` and `#![forbid(unsafe_code)]` intact
- [ ] `./scripts/verify.sh` 8/8 gates pass
