# Master Issue Register

**Baseline Commit:** `8b60b5a` (`main`) | **Last Updated:** 2026-12-15T06:12:00Z

## Live Issue Dashboard
| Status | Count |
|---|---:|
| Discovered | 34 |
| Active / In Progress | 0 |
| Pending Proposal / Review | 0 |
| Implementing | 0 |
| Verifying | 0 |
| Resolved | 34 |
| Blocked / Deferred / Rejected | 0 |

## Issue Index (Authoritative Schema: `engineering/governance/issues.json`)

| ID | Wave | Sev | Conf | Subsystem | Title | Status |
|---|---|---|---|---|---|---|
| ISS-001 | W1 | CRIT | CONFIRMED | `storage` | `INSERT OR REPLACE` cascade-deletes reminders, dependencies, subtasks, routine history | resolved |
| ISS-002 | W1 | CRIT | CONFIRMED | `persona` | Self-switch re-entrant `RwLock::read()` deadlock in `switch_persona` | resolved |
| ISS-003 | W1 | CRIT | CONFIRMED | `persona`/`storage` | Cross-persona conversation/message bleed in `select_conversation` & `ChatRepository` | resolved |
| ISS-004 | W1 | CRIT | CONFIRMED | `emotion` | Circadian 1Hz tick saturates PAD to `±1.0`; lost direction/cues; mapper/prose bugs | resolved |
| ISS-005 | W1 | HIGH | CONFIRMED | `persona`/`storage`/`app` | `delete_persona` stale-snapshot chat wipe, lockless active delete, emotion flush race | resolved |
| ISS-006 | W1 | HIGH | CONFIRMED | `core` | `AppConfig::save_to_path` crashes (`ENOENT`) on bare relative `--config` path | resolved |
| ISS-007 | W1 | HIGH | CONFIRMED | `heartbeat` | `Instant` phase drift skips ~50% of 1s ticks; `tick_seq` rewind; unawaited shutdown | resolved |
| ISS-008 | W1 | HIGH | CONFIRMED | `progress` | `cancel()` ignores `cancellable`, emits false failure; window flash; 20Hz UI noise | resolved |
| ISS-009 | W1 | MED | CONFIRMED | `storage` | `VerifyRepository::get_report` fails on `{}`; `LibraryRepository` decline/upsert bugs | resolved |
| ISS-010 | W2 | CRIT | CONFIRMED | `engine`/`app` | SSE split UTF-8 corruption, silent truncation, no header timeout, prefilled `</think>` leak | resolved |
| ISS-011 | W2 | CRIT | CONFIRMED | `agents` | `/v1/v1` 404 on `/v1` `base_url`; fake Bearer auth; cancel/timeout transport gaps | resolved |
| ISS-012 | W2 | CRIT | CONFIRMED | `verify`/`app` | CoV discards `json_mode`, rubber-stamps non-JSON as Confirmed, starves evidence | resolved |
| ISS-013 | W2 | HIGH | CONFIRMED | `agents`/`app` | Redacted tool errors; beacon tool scope leak; stuck `Running` cards; error history bleed | resolved |
| ISS-014 | W2 | HIGH | CONFIRMED | `memory` | `list_persona_facts` caps at 50; 5-min consolidation duplicates Knowledge facts endlessly | resolved |
| ISS-015 | W2 | MED | CONFIRMED | `memory` | `ScopedSqliteVectorStore` cache race; `format_recalled_context` break; non-ASCII embedder | resolved |
| ISS-016 | W2 | HIGH | CONFIRMED | `context` | `PersistenceClassifier` inverted >=12-word confidence & operational precedence drops facts | resolved |
| ISS-017 | W2 | HIGH | CONFIRMED | `context` | `ContextAssembler` exceeds token budget; injects Error/Cancelled turns; fragile JSON tier | resolved |
| ISS-018 | W2 | CRIT | CONFIRMED | `library`/`app` | Unchanged `New`/`Failed` files re-hashed every 10s; deleted/symlink scan bugs | resolved |
| ISS-019 | W2 | HIGH | CONFIRMED | `library`/`memory`/`app` | Global library vs single-persona Engram conflict; `ingest_file` races & chunk leaks | resolved |
| ISS-020 | W3 | HIGH | CONFIRMED | `calendar`/`storage` | `rrule` subsecond truncation drops 1st occurrence; active recurring window miss; clock skew | resolved |
| ISS-021 | W3 | CRIT | CONFIRMED | `beacons`/`core`/`storage` | Non-toasting beacons invisible in UI; cross-persona dedup/cooldown & dismiss-respawn loop | resolved |
| ISS-022 | W3 | HIGH | CONFIRMED | `beacons`/`storage` | Recurring beacons silent; completed/healthy beacons stay open; expired snooze toast; `kind_json` lost | resolved |
| ISS-023 | W3 | HIGH | CONFIRMED | `app` | Startup `run_catchup_tick` runs before `EventBus` subscriber, losing downtime reminders | resolved |
| ISS-024 | W3 | HIGH | CONFIRMED | `app`/`beacons` | Focus Mode, Quiet Hours, Verify, and Tools settings reset on every restart | resolved |
| ISS-025 | W3 | MED | CONFIRMED | `app` | Auto-rename checks `"General"` instead of `"New Chat"` and never refreshes UI title | resolved |
| ISS-026 | W4 | HIGH | CONFIRMED | `ui`/`app` | Chat composer unfocused on launch, no IME/cursor/mid-text edit, unbounded height, draft drop | resolved |
| ISS-027 | W4 | HIGH | CONFIRMED | `ui` | `390px` inspector clips `Rules`/tabs/buttons; nested scroll traps; `progress-ops-scroll` `min_h_0` | resolved |
| ISS-028 | W4 | HIGH | CONFIRMED | `ui`/`app` | Stubbed Persona/Calendar/Thread/Beacon-settings CRUD editors; unwired `RefreshBeacons`; UTC Day/Agenda | resolved |
| ISS-029 | W4 | HIGH | CONFIRMED | `ui` | `EngineStatus` wipes unrelated errors; `Hydrated` leaks state; unguarded emotion; missing `cx.notify()` | resolved |
| ISS-030 | W4 | HIGH | CONFIRMED | `ui` | Markdown tables mash cells; nested lists/code corrupt blocks; links drop URLs | resolved |
| ISS-031 | W4 | MED | CONFIRMED | `ui`/`app` | Progress window close handle leak; Decline contrast; font reload ignores disk & duplicates buffers | resolved |
| ISS-032 | W5 | MED | CONFIRMED | `agents`/`beacons`/`calendar`/`library`/`ui` | Unbounded `chrono::Duration`/`DateTime` arithmetic panics & settings `cooldown_secs + 60` overflow | resolved |
| ISS-033 | W5 | LOW | CONFIRMED | `app`/`persona` | GPUI `progress_win.borrow_mut()` held across window callbacks; duplicate `to_prompt_prose()` under lock | resolved |
| ISS-034 | W5 | LOW | CONFIRMED | `persona` | `repro_iss002` busy-spin & runtime init inside 2s timeout flakes under parallel CI | resolved |
