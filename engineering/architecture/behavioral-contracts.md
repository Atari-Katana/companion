# Behavioral Contracts (Reconstructed from Specs, Tests, and Public APIs)

1. **Dreadnought HTTP/SSE (`crates/engine`, `docs/design/dreadnought-contract.md`):**
   - Base URLs may omit or include `/v1`; client must normalize cleanly without producing `/v1/v1`.
   - `chat_stream` must separate `<think>...</think>` and `delta.reasoning_content`/`thinking` without leaking reasoning into `MessageRecord.content`, preserve partial content on `CancelGeneration`, and report truncated streams without `[DONE]`/`finish_reason` as errors (never `Completed`).
   - `DreadnoughtClient` omits `Authorization` when `api_key` is absent/blank.
2. **Persona & Memory Isolation (`crates/persona`, `crates/memory`, `crates/storage`):**
   - Conversational memories, conversations, messages, emotion snapshots, and `Persona(id)` beacons must remain strictly isolated per `PersonaId`.
   - `library_files` is presented globally in UI (`docs/architecture.md:108`); library provenance chunks (`library:{rel_path}#chunk:*`) must be accessible cleanly across personas while keeping conversational facts isolated.
   - Deleting a persona must require `>1` personas, switch away if active, purge persona scope (including beacons & cursors), and preserve active persona's live chat state.
3. **Calendar & Routines (`crates/calendar`, `crates/storage`):**
   - Updating an event, task, or routine must preserve existing reminders, reverse dependencies, subtasks, and `routine_materializations`.
   - Bidirectional event<->task completion sync must be atomic without clobbering `InProgress`/`Blocked` states on no-op updates.
4. **Attention Beacons (`crates/beacons`, `crates/app`):**
   - Scoped `(scope_key, dedup_key)` uniqueness; Persona A's beacons/cooldowns must never leak to or suppress Persona B.
   - Startup downtime reminders and non-toasting `Advisory`/`Actionable` beacons must surface in GPUI; resolved tasks/events and healthy engine recovery must clear their open beacons.
5. **Chain of Verification (`crates/verify`):**
   - Step 3 verifier must remain strictly blind to Step 1 draft (`DRAFT_LEAK_GUARD` invariant).
   - Malformed/non-JSON verification steps must never silently emit `"Confirmed"` (`0 discrepancies`).
6. **GPUI Workbench (`crates/ui`):**
   - Zero blocking I/O on GPUI render thread; all inspector controls within `390px` width must remain visible/clickable; composer must accept keyboard typing cleanly on launch and preserve drafts across valid UI states.
