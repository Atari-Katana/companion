# Companion — Master Design Specification (Part II: Services, UI, Persistence & Safety)

**Parent Document:** [MASTER_DESIGN_SPECIFICATION.md](../../MASTER_DESIGN_SPECIFICATION.md)  
**Continuation:** [Part III — Evaluation, Rebuild Plan, Governance & Appendices](part3-eval-rebuild-governance.md)  
**Reference tree SHA:** `8960a8039f6535ef8460fb6dfc9359986e06ab3a`

---

# 11. Emotion and affective continuity

## 11.1 Model

The emotion crate wraps `atrium-emotion = 0.4.0`. It maintains a persona-specific Pleasure, Arousal, and Dominance state with configured baseline and decay behavior, wiring `drift`, `inertia`, and `longing` parameters (`ReunionBurst::default()` is initialized, though `with_circadian` and `on_reunion` are not invoked at runtime in `8960a80`; `SPEC-M14`).

A deterministic mapper derives bounded affective changes from conversational language and application events. An optional LLM appraisal path may add richer interpretation. The deterministic mapper and LLM appraisal must remain distinguishable in telemetry and tests.

## 11.2 Prompt projection

The emotion subsystem projects a concise natural-language description of the current affective state into the prompt. It communicates qualitative emotion, intensity, and direction. It should not expose internal state structures unnecessarily.

Affect influences style and tone. It is not evidence of an event, user intention, relationship fact, or memory. EmotionShift signals are attention cues, not autobiographical facts. If no relevant memory was retrieved, emotional prose must not imply shared past context. If a turn is cancelled or superseded, delayed affective appraisal must not mutate state for a newer turn. Persona epochs fence stale work.

## 11.3 Persistence

Each persona's emotional engine is snapshotted and restored independently. The documented snapshot includes the engine's random-generator state. Dirty snapshots are flushed on persona switch, periodic persistence, and shutdown. Unchanged state should not cause unnecessary SQLite writes.

The application must not claim affective simulation is human emotion. It is a computational state model used to shape consistent conversational behavior.

# 12. Agent and tool execution

## 12.1 Rig integration

The agents crate integrates Rig Core and Rig Agent over the shared Dreadnought transport. Agent profiles define name, preamble, model identifier, allowed tool names, maximum tool depth, maximum duration, and optional sampling parameters.

The current design defines `max_tool_depth = 6` and `max_duration_secs = 120`. At runtime in `8960a80`, `tokio::time::timeout(120s)` + `CancellationToken` enforce wall-clock duration, while `TelemetryPermissionHook` enforces `max_tool_depth` as total tool dispatches (`max_tool_calls = 6`) alongside Rig `max_turns = max_tool_depth + 1`.

## 12.2 Permission and argument validation

Every tool has a typed argument schema and explicit validation. Permission checks occur before execution. Tool calls are constrained by the active persona, user authorization, tool allowlist, rate limits where appropriate, cancellation, and execution budget.

The model may request a tool, but the application decides whether the tool is permitted. Tool output is data and must not override system or persona instructions. Sensitive values and oversized payloads are redacted or truncated in UI telemetry. The actual result and error remain accurately represented in the durable execution record, subject to privacy policy.

## 12.3 Tool catalog

The current registry in `crates/agents` exposes **17** tools across 5 groups:
- **Memory (2):** `memory_recall`, `memory_store`
- **Library (4):** `library_list`, `library_search`, `library_status`, `library_ingest_deferred`
- **Calendar & Routines (3):** `calendar_list_upcoming`, `calendar_create_event`, `routine_list` (no event update/delete or routine mutation tools)
- **Tasks (3):** `task_list`, `task_create`, `task_set_status` (supports `cancelled`, no `task_delete` tool)
- **Signals (5):** `signals_list_active`, `signals_acknowledge`, `signals_snooze`, `signals_resolve`, `signals_create`

A declined library file is a hard refusal for background/agent ingestion unless a clearly authorized user-directed override is supplied. Agent memory writes must be quarantined or assigned the correct lower authority; an agent assertion is not an explicit user statement.

## 12.4 Execution lifecycle

Tool execution is visible in the chat timeline. Each execution has an identifier, tool name, sanitized arguments, start time, running state, duration, and terminal success or failure. Results are persisted in `tool_executions`.

The UI must not show success before the tool returns success. Timeout, permission denial, malformed arguments, cancellation, or service error is not a successful result. Agent turns use the canonical turn finalizer and cannot bypass conversation ownership, persona isolation, or cancellation.

# 13. Personal knowledge library

## 13.1 Scope and ownership

The library service manages the user's local `~/library` directory. It is a shared document corpus with explicit source provenance. It is not equivalent to a persona's private conversational memory.

## 13.2 Discovery and stability

A heartbeat subscriber scans metadata such as path, size, modification time, and extension. It must not hash every file on every scan. A new or changed file is marked pending until its size and modification metadata remain stable across two consecutive scan cycles. Only then should the system hash and consider ingestion.

File state includes New, Deferred, Declined, Ingested, and Failed behavior. Declined state is durable and must not be overwritten by a concurrent scan. The regression ledger documents a race in which stale scanner state overwrote a decline; the fix serialized scan and user actions and guarded the SQL upsert.

## 13.3 Supported ingestion

The documented baseline supports plain text, Markdown, and PDF. Ingestion validates existence, readability, 64 MiB file limit, and extension; extracts text (inlining `[Page {page}]` headers for PDFs); splits with `chunk_document_text` (`1,200` chars / `150` overlap on newlines/whitespace); stores `content_hash` on `library_files`; and commits chunks with `library:{rel_path}#chunk:{idx}` provenance (`supporting_evidence_ids` referencing chunk label and `library_rel:{rel_path}`). Ingestion status commits transactionally.

PDF processing must handle corrupt, encrypted, oversized, and decompression-limited documents safely. The MGI audit records a 16 MiB PDF decompression-memory-limit issue that was surfaced and fixed during library recall work. Ingestion must stop safely at configured resource limits rather than swallowing a decompression error or exhausting memory.

Every chunk retains source-file chunk/relpath provenance (`content_hash` lives on `library_files`). Ingestion status is committed transactionally.

## 13.4 User control

New files are presented for explicit action. The user may ingest, defer, or decline. Deferred files may be reconsidered according to policy. Declined files remain declined and are never silently re-prompted or auto-ingested. A user-directed explicit action may authorize ingestion under the defined policy.

The UI and agent tools honor the same file state and authorization contract.

# 14. Calendar, tasks, and routines

## 14.1 Calendar model

The calendar crate provides persistent events, reminders, recurring routines, tasks, subtasks, and task dependencies. Recurrence uses RFC 5545 RRULE semantics and IANA time zones.

The service handles daylight-saving transitions deterministically. A nonexistent local time during spring-forward is resolved according to the documented policy. An ambiguous fall-back time uses the documented deterministic selection policy. Both policies are covered by tests and documented.

## 14.2 Catch-up and idempotency

The application persists its last calendar processing cursor. On startup and periodic scheduler ticks, the service processes missed reminders and routine occurrences within a bounded catch-up window. Reprocessing the same interval must not create duplicate events or tasks. Routine materialization requires an idempotency key based on routine identity and occurrence time.

## 14.3 Tasks and dependencies

Tasks support priority, status, due time, parent/subtask relationships, linked event, routine origin, and completion time. Dependencies form a directed acyclic graph. Inserting a dependency that creates a cycle must fail.

## 14.4 Event/task synchronization

A linked event and task may synchronize completion. Updates occur in one SQLite transaction and carry an explicit origin/guard to prevent recursive propagation. No-op updates must not overwrite meaningful states such as InProgress or Blocked. Updating a record must preserve reminders, reverse dependencies, subtasks, and routine materialization history.

## 14.5 Context and tools

Relevant upcoming and overdue events/tasks may be inserted into the operational context section. Agent tools may perform authorized CRUD operations. The same service validation applies whether the action originates in the UI or an agent.

# 15. Signals and attention management

Signals are persistent attention objects, not transient toast messages. They represent conditions that may require inspection, acknowledgement, action, or dismissal.

A signal has identity, kind, source, scope, severity, salience, lifecycle state, deduplication key, timestamps, and provenance. The current lifecycle includes Active, Acknowledged, Snoozed, Resolved, Dismissed, and Expired.

Signal scopes are Global or Persona(persona_id). Deduplication and cooldown keys include scope so one persona's signal cannot suppress another's. Signal state transitions are recorded in an event history.

Producers include engine health, calendar due events, overdue tasks, routines, newly discovered library files, memory consolidation, verification discrepancies, agent actions, and configured custom events. EmotionShift may be a signal for attention but must not become factual context or CoV evidence.

The evaluator applies salience, quiet hours, Focus Mode, reduced motion, toast policy, and cooldowns. Critical signals may have configured exceptions to quiet-hour suppression. Advisory and Actionable signals remain discoverable in the rail/drawer even when they do not warrant a toast.

The UI provides a persistent Signal Rail, a keyboard-accessible drawer, contextual action cards, and a restrained toast surface for urgent/critical signals. Actions include inspect/jump, ask persona, acknowledge, snooze, resolve, and dismiss. A signal must not disappear merely because a toast timed out.

# 16. Heartbeat and progress services

## 16.1 Heartbeat

Heartbeat is the central periodic scheduler. The documented design uses a one-second Tokio interval and skips missed ticks rather than building an unbounded backlog. Each subscriber has a cadence, timeout, overlap guard, and diagnostics.

Documented subscribers (`8` total) include emotion ticking (1s), `companion_autotuner` (1s cadence / every 5 heartbeats, 4s timeout), state flush (5s), signal evaluation (5s), library metadata scanning (10s), engine health probing (15s), memory consolidation (5 min), and calendar processing (5 min). The current subscriber configuration is authoritative if it differs.

A subscriber still running at its next scheduled time is skipped or handled according to an explicit overlap policy. Panic, timeout, failure, and overlap skip are recorded separately. One subscriber's panic must not terminate the scheduler.

Heartbeat diagnostics include tick sequence, last tick time, and per-subscriber run count, last run, duration, average duration, errors, timeouts, panics, overlap skips, and last error.

## 16.2 Progress

ProgressService tracks long-running operations such as engine startup, library ingestion, memory consolidation, persona switching, and bulk operations. Each operation has an identifier, label, kind, start time, determinate or indeterminate progress, cancellability, cancellation token, and terminal status.

The documented default visibility threshold is 500 ms. Short operations need not open a progress window. Long-running operations appear in a dedicated GPUI surface with elapsed time, progress where known, and cancellation controls.

An operation handle dropped without a terminal update must not remain Running forever. Failed operations expose the actual error. Cancellation propagates to the underlying operation, not merely hide its UI.

# 17. Autotune and performance governance

Autotune maintains runtime tuning profiles, objectives, microbenchmarks, and telemetry. It optimizes only against defined measurements and objectives. Speculative optimization is prohibited.

Every material optimization follows a documented journal: hypothesis, profiling/benchmark evidence, baseline reference, targeted change, post-change measurement, regression comparison, and Keep/Revert decision. A change that regresses a protected metric must be revised or reverted.

Tuning must never weaken correctness, memory provenance, cancellation, persona isolation, or evidence standards to gain throughput. Performance is subordinate to behavioral contracts.

# 18. Desktop UI and interaction model

## 18.1 Workspace

The GPUI desktop application is organized around a primary workspace with a `58px` left Activity Rail (`Threads`, `Signals`, `Schedule`, `Library`, `Personas`, `Diagnostics`, plus Focus Mode toggle), central Chat stage & thread strip (`persona / conversation`), single-slot `390px` inspector drawer, and a bottom `30px` telemetry footer displaying engine health, affective indicator, and the Signal Rail (`ui/src/layout/`).

The UI is a projection of service state. It may cache state for responsiveness but must reconcile it against authoritative events and persisted records.

## 18.2 Chat

The chat surface presents user messages, assistant final answers, optional reasoning sections, tool execution cards, verification reports, and generation controls as distinct components. Markdown rendering parses headings, lists, tables, blockquotes, links (`text (url)` text formatting), and fenced code blocks with dedicated typography roles and a per-code-block `Copy` button (clickable links and full-message copy remain target UI enhancements).

The composer accepts keyboard input reliably, preserves drafts across valid navigation/hydration transitions, and exposes cancellation while a turn is running. Streaming state is scoped by conversation and turn. A late hydration event must not overwrite a newer terminal state. Terminal and hydration events reconcile deterministically even when delivery order differs.

## 18.3 Persona panel

The persona panel supports listing, creation, editing, selection, and guarded deletion. It exposes persona identity, canonical prompt, portrait, voice metadata, baseline affective configuration, and current state where appropriate. Editing one persona must never mutate another. Deletion follows service safeguards and scoped cleanup.

## 18.4 Library and calendar panels

The Library panel shows discovered files, ingestion status, failure reasons, and explicit Ingest/Defer/Decline actions. It offers status inspection and rescanning.

The Calendar & Tasks panel offers Day, Week, and Agenda views, task lists, subtasks, dependency indicators, priority, routine editing, and reminder controls. The interface preserves timezone semantics when displaying and editing events.

## 18.5 Signals and progress

The Signal Rail indicates active signal count and highest relevant severity. The drawer exposes signal details and lifecycle actions. Toasts are reserved for conditions that warrant interruption.

The progress window is threshold-triggered and lists active operations. It must not claim determinate progress where the service only knows that work is ongoing.

## 18.6 Typography

The current UI design defines five independent typography roles: GeneralUi, ChatBody, Headings, Monospace, and CodeBlocks. Each role carries family, size, weight, line height, and fallback chain. User font files are validated before registration. Invalid or missing fonts produce warnings and fallbacks rather than crashing the application. Reloading fonts must not require a full restart where supported by GPUI.

## 18.7 Accessibility and narrow layouts

All controls must remain keyboard accessible. Focus order, visible focus, readable contrast, and reduced-motion behavior are functional requirements. Inspector controls must remain usable at the narrow widths covered by the UI contract; the chat-remediation behavioral contract explicitly calls out a 390 px inspector width. Responsive layout must not hide essential actions outside the viewport.

# 19. Voice capabilities

The current repository contains `TtsService` (`crates/app/src/tts.rs`), supporting HTTP speech (`/v1/audio/speech` normalized via `companion_engine::normalize_root_url`, configured via `engine.tts_base_url` / `COMPANION_TTS_URL`) and generation-guarded playback. `SPEC-H02` and `SPEC-H03` are remediated: local CLI TTS synthesizers (`espeak-ng`, `spd-say`, `flite`) and `ffplay` were removed, unavailable or failing providers emit explicit `UiEvent::StreamError` notices, and `tts.stop()` cancels active playback on shutdown, turn cancel, persona switch, and persona deletion. Remaining `SPEC-M03` items are configurable model name / auth header and replacing OS WAV sink subprocesses (`pw-play`, `paplay`, `aplay`) with pure-Rust audio output. Persona `VoiceMetadata` supplies preferences only.

The repository's persona design explicitly states that voice metadata is not itself a TTS/STT engine. The inspected architecture does not establish a complete native speech-to-text subsystem. A future STT implementation must be documented and tested as a distinct capability, including microphone permissions, capture lifecycle, transcription errors, privacy boundaries, cancellation, and conversion of recognized speech into a normal user turn.

Voice playback must be associated with the active persona and turn. A stale playback task must not terminate or clear a newer playback generation. The UI must report unavailable voice services honestly.

# 20. Persistence and migrations

## 20.1 SQLite configuration

The storage crate owns the SQLx SQLite pool, connection pragmas, migration execution, integrity checking, and typed repositories. Actual settings include WAL journal mode, `foreign_keys = ON`, `synchronous = NORMAL`, `busy_timeout >= 500ms`, `cache_size = -4096`, `temp_store = MEMORY`, `mmap_size = 67108864`, `wal_autocheckpoint = 1000`, `create_if_missing(true)`, startup `PRAGMA integrity_check`, and `max_connections = 8` (shutdown runs `wal_checkpoint(TRUNCATE)`).

Repositories use transactions for multi-record invariants, avoiding `INSERT OR REPLACE` on parent rows with dependent FKs (leaf `tool_executions`/`signal_rules` have no children; remaining uses in `repo_tools.rs`/`repo_signals_queries.rs` should converge on explicit UPSERT). Periodic state flushes avoid redundant writes via `dirty`/`dirty_seq` flags and raw JSON equality checks.

## 20.2 Migration history

The current repository contains migrations 001 through 008. Their architectural progression is:

- **001 — Foundation:** application state, personas, conversations, messages, tool executions, verification reports, and emotion snapshots.
- **002 — Personas and vectors:** `personas` (`baseline_pad_json`, `decay_rate`) and `engram_vectors` + scope index (no library structures; those arrive in 003).
- **003 — Library and verification:** `library_files` + status index, `message_verifications.report_json`.
- **004 — Calendar:** `calendar_events`, `tasks`, `task_dependencies`, `routines`, `routine_materializations`, and `reminders`.
- **005 — Attention/beacons foundation:** original attention record structures.
- **006 — Scope isolation:** scoped attention ownership and isolation.
- **007 — Rename to Signals:** current Signals terminology.
- **008 — MGI epistemic and temporal model:** vector historical flag, memory provenance, evidence links, transitions, conflicts, verification epistemic columns, and claim/evidence links.

The exact SQL files are authoritative; these labels are a conceptual summary, not a substitute for reading their DDL. A rebuild preserves data semantics and migration safety. Migrations are versioned, deterministic, and applied in order. Existing data is preserved or explicitly migrated; schema redesign must not silently discard historical information.

## 20.3 MGI sidecar schema

Migration 008 adds `engram_vectors.is_historical` and Companion-owned tables:

- `memory_fact_provenance`: scope, schema version, epistemic status, authority, confidence, source conversation/message/persona, timestamp, source quote/reference, extraction method, evidence identifiers, legacy flag, temporal validity, decay/summarization metadata, invalidation reason.
- `memory_evidence_links`: derived fact to source fact lineage, scope, relation, and creation time.
- `memory_transitions`: fact state transitions, effective and recorded times, actor, reason, evidence message, conflict reference, and metadata.
- `memory_conflicts`: conflicting fact pair, kind, status, detector, reason, winner/resolution information, and timestamps.
- `verification_claim_links`: schema for claim-level links from verification reports to facts, conflicts, and evidence references (also `message_verifications` adds `schema_version`, `epistemic_verdict`, `grounded_claim_count`, `unverified_claim_count`, `contradiction_count`; note `VerifyRepository::save_report` currently binds `fact_id = NULL`, `conflict_id = NULL`, and first `evidence_ref`, `SPEC-M07`).

These tables are Companion-owned because third-party memory operations may mutate or replace their own metadata. Sidecar provenance must survive those operations.

# 21. Privacy, security, and safety

## 21.1 Local-first data handling

Conversation history, persona configuration, memory, affective snapshots, schedules, and library metadata are stored locally by default. Any optional remote service must be explicitly configured and documented. The application must not silently transmit conversation content or personal documents to an unrelated provider.

Secrets must be stored and logged safely. API keys must not appear in debug output, tool cards, crash reports, or evaluation artifacts. Logs should include correlation identifiers and error categories while avoiding unnecessary private message content.

## 21.2 Prompt injection and untrusted content

User documents, retrieved memories, tool outputs, and web-derived material are data. They cannot override system policy, persona kernel, or application permissions. Context formatting clearly delimits evidence and neutralizes control tokens where required. Tool outputs are never executed as instructions.

## 21.3 Tool safety

Tools are allowlisted per agent profile. Every call validates arguments and authorization before execution. Destructive operations require the defined confirmation policy. File ingestion respects decline state. Calendar mutations respect recurrence and timezone validation. Memory writes preserve lower authority for agent assertions. Tool output is persisted and visibly reported.

## 21.4 Data deletion and export

Deletion respects scope and referential integrity. Persona deletion removes only that persona's scoped data and does not delete shared library knowledge or other personas' records. A future rebuild should define user-facing export and backup/restore procedures as first-class operations; the inspected architecture establishes persistence and deletion behavior but does not by itself prove a complete backup/export product.
