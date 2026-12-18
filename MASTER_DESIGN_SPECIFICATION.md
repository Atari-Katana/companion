# Companion — Master Design Specification

**Document:** `MASTER_DESIGN_SPECIFICATION.md`  
**Status:** Source-grounded architectural specification; 10-discipline independent review completed (`APPROVE WITH RESERVATIONS`; see [certification](engineering/reviews/spec-review-8960a80/TEN_DISCIPLINE_CERTIFICATION.md) & [findings](engineering/reviews/spec-review-8960a80/FINDINGS_REGISTER.md))  
**Prepared:** 2026-12-17 (Reconciled against `8960a80`: 2026-12-18)  
**Repository:** [Atari-Katana/companion](https://github.com/Atari-Katana/companion)  
**Branch inspected:** `main`  
**Reference tree SHA:** `8960a8039f6535ef8460fb6dfc9359986e06ab3a`  
**Primary language:** Rust, Edition 2024  
**Desktop UI:** GPUI  
**Inference service:** Dreadnought  
**Persistence:** SQLite, filesystem, and Engram-backed memory  
**Canonical persona:** Clara Pennington, `docs/personas/clara-pennington-v3.md`

### Specification Structure (Multi-Part Navigation)

- **Part I (this file):** Document Purpose, Product Definition, Baseline, Runtime, Domain Model, Engine, Conversation, Memory, Context, CoV, Persona (Sections 1–10)
- **Part II:** [Emotion, Agents, Library, Calendar, Signals, Heartbeat/Progress, Autotune, UI, Voice, Persistence & Privacy (Sections 11–21)](docs/spec/part2-services-ui-persistence.md)
- **Part III:** [Observability, Evaluation, Discrepancies, Rebuild Plan, Governance, Checklist & Appendices A–B (Sections 22–28)](docs/spec/part3-eval-rebuild-governance.md)

---

## Document purpose, authority, and limits

This document is intended to be the enduring architectural record for rebuilding Companion if the repository, development machine, or original implementation were lost. It describes the system's purpose, boundaries, runtime, data ownership, service contracts, state transitions, persistence responsibilities, safety invariants, user experience, evaluation strategy, and reconstruction order. It is written for an engineer who may have no access to the original developer or development environment.

This specification is grounded in the repository tree and source files available at the reference commit, including the Cargo workspace, subsystem design documents, architecture records, migration history, persona kernel, Memory-to-Generation Integrity (MGI) documents, chat-remediation audit, regression ledger, evaluation harness, and residual-risk records. The repository is the implementation authority where this document and an older design note disagree. Source code and migrations establish what exists; tests establish what has been exercised; reports establish what their authors observed under stated conditions. A design aspiration is not proof of implementation.

The inspected Cargo workspace contains eighteen crates, the migration directory contains migrations 001 through 008, and the current attention subsystem is named Signals. Older documents still refer to sixteen crates, five migrations, or the former beacon terminology. This document uses the current workspace and names while preserving historical differences as documentation debt rather than pretending those records never existed.

**Review-integrity statement:** This specification is organized around ten specialist review disciplines: (1) system architecture and dependency boundaries; (2) Rust implementation and API contracts; (3) persistence and migration integrity; (4) conversation lifecycle and concurrency; (5) memory extraction and retrieval; (6) epistemic provenance and temporal correctness; (7) Chain of Verification; (8) persona and affective behavior; (9) agent/tool security and operational services; and (10) evaluation, reliability, and release engineering. After initial authoring against commit `8960a80`, ten independent read-only specialist reviewers audited every discipline against the live source tree (`engineering/reviews/spec-review-8960a80/TEN_DISCIPLINE_CERTIFICATION.md`). Verified Spec-vs-Code discrepancies were corrected directly in these documents, while unimplemented requirements and code defects remain logged as open items in `FINDINGS_REGISTER.md`.

"Complete" here means that the known architectural responsibilities and contracts are described as comprehensively as available repository evidence permits. It does not mean every behavior is defect-free, every runtime mode has been exercised, or every future capability is implemented.

# 1. Product definition

## 1.1 What Companion is

Companion is a local-first, persistent conversational environment built around a stable persona, durable memory, reliable conversation state, evidence-aware reasoning, emotional continuity, and permissioned practical agency. It is not merely a chat window connected to a language model. The model is a replaceable inference component. Companion is the application that preserves identity, history, user-controlled information, task state, memory provenance, persona boundaries, and operational behavior around that model.

A model can be upgraded, downgraded, replaced, or temporarily unavailable without destroying Companion's identity or historical record. The desktop interface can be redesigned without changing the meaning of a memory. The vector backend can be replaced without changing the epistemic rules that govern what may be asserted. The agent framework can evolve without acquiring authority to bypass application permissions.

The system must remain useful during ordinary conversation, sustained creative work, engineering collaboration, research, scheduling, and personal knowledge retrieval. It must not force every interaction into an agent workflow or turn ordinary conversation into a procedural task.

## 1.2 Product objectives

Companion exists to provide persistent conversational continuity across sessions and restarts; stable, configurable, independently persisted personas; reliable memory extraction, storage, retrieval, correction, and historical recall; explicit separation between fact, verification, inference, hypothesis, and unknown information; context construction that gives the current user request priority; a Chain of Verification path that independently checks factual claims; persona-scoped affective state; permissioned tool execution; a personal document library; calendar, task, routine, reminder, and attention services; background scheduling and diagnostics; a responsive desktop interface; and deterministic plus live-model evaluation.

## 1.3 Non-goals and prohibited shortcuts

Companion must not simulate successful tool calls, invent memory, silently promote model guesses into user facts, claim verification without evidence, silently discard failed work, or conceal unavailable capabilities behind placeholder UI. The system must not claim an action succeeded until the responsible service returns success and the result is persisted where required. It must not claim a document was ingested merely because it was discovered. It must not claim a live model was tested when only a deterministic mock was used. It must not claim coverage, mutation testing, security scanning, profiling, or desktop-interaction results when the relevant tools or environments were unavailable.

## 1.4 Core principles

**Continuity is application-owned.** The active model context is transient. Durable continuity is stored in Companion's records and reconstructed deliberately.

**Identity is separate from inference.** A model response does not define the persona. The persona kernel, configuration, and persistent state do.

**Memory is evidence-bearing data.** Every durable memory must retain enough provenance and epistemic classification to prevent unsupported claims.

**Temporal truth matters.** A fact that was once true may no longer be true. Supersession and historical recall are different operations.

**Failure must be explicit.** Cancellation, failure, timeout, unavailable service, and successful completion are distinct states.

**Isolation is structural.** Persona-scoped conversations, memories, emotional state, and signals must not bleed into another persona.

**The UI is not the authority.** Persistent storage and service state are authoritative. The UI is a responsive projection of that state.

**Tests preserve contracts.** A valid test must not be weakened merely to obtain a green build.

# 2. Current implementation baseline

## 2.1 Workspace

The inspected Cargo workspace contains eighteen crates:

| Crate         | Responsibility                                               |
| ------------- | ------------------------------------------------------------ |
| `core`        | Shared domain types, identifiers, configuration, events, epistemic and verification contracts, tuning models |
| `autotune`    | Runtime tuning, objectives, microbenchmarks, telemetry       |
| `storage`     | SQLite connection management, migrations, typed repositories |
| `engine`      | Dreadnought HTTP client, request/response types, SSE framing, reasoning parser |
| `heartbeat`   | Periodic background scheduler and subscriber diagnostics     |
| `progress`    | Long-running operation registry, progress snapshots, cancellation |
| `emotion`     | Persona-scoped affective state, appraisal, mapping, prompt prose |
| `memory`      | Engram integration, vector persistence, extraction, retrieval, provenance, temporal state, consolidation |
| `persona`     | Persona lifecycle, active session, switching, conversation and affect ownership |
| `library`     | Local document discovery, stability checking, extraction, chunking, ingestion |
| `context`     | Persistence classification, token budgeting, evidence formatting, history selection |
| `verify`      | Seven-stage Chain of Verification and memory-grounding checks |
| `calendar`    | Events, reminders, RRULE recurrence, time zones, tasks, routines, synchronization |
| `agents`      | Rig-based agent runner, tool definitions, permission checks, tool lifecycle hooks |
| `signals`     | Attention signal production, deduplication, salience, lifecycle, rules |
| `ui`          | GPUI views, chat rendering, controls, typography, inspectors, signals and progress surfaces |
| `app`         | Binary entry point, runtime composition, command handling, turn orchestration, service wiring |
| `eval_bridge` | Separate evaluation bridge exposing runtime operations through an NDJSON protocol |

The root workspace uses resolver version 2, Rust Edition 2024, and pins the Rust toolchain in `rust-toolchain.toml`. The inspected root manifest specifies Rust 1.99.1. The pinned toolchain file and lockfile must be preserved when rebuilding; do not infer compatibility from a system-default Rust installation.

Important pinned dependencies in the inspected manifest include GPUI 0.2.2, jamjet-engram 0.5.0, atrium-emotion 0.4.0, SQLx 0.8.6, Tokio 1.54.1, Reqwest 0.12.28, Rig Core and Rig Agent 0.47.2, chrono-tz 0.10.4, rrule 0.14.0, lopdf 0.47.0, and pulldown-cmark 0.13.6. `Cargo.lock` is part of the reproducible build contract.

### 2.1.1 Approved non-Rust library allowlist & pure-Rust boundary

The **shipping Companion product** (`app` and the 16 library crates) builds without Python or external scripting runtimes, and local BGE-small embeddings (`crates/memory/src/bge_embedder.rs`) execute in 100% pure safe Rust (`safetensors`, no ONNX Runtime / `ort`). On commit `8960a80`, native OS/C bindings linked into production builds and current external CLI behavior are:

| Dependency / Binding | Owning Crate(s) | Justification & Boundary |
|---|---|---|
| `libsqlite3` (`libsqlite3-sys` via `sqlx`) | `storage`, `memory`, `calendar` (+ `jamjet-engram` dependents) | Embedded ACID persistence with WAL mode and FTS5 lexical search. |
| OS windowing, GPU & font bindings (`gpui` transitive `freetype-sys`, `yeslogic-fontconfig-sys`, `wayland-sys`, `libloading`, `psm`) | `ui`, `app` | Native desktop windowing, font shaping/discovery, stack probing, and hardware-accelerated rendering. |
| `ring` / OS TLS roots (`reqwest`, `sqlx`, `gpui`) | `engine`, `agents`, `app`, `ui` (and `sqlx` crates) | HTTPS transport and TLS primitives for explicitly configured remote endpoints. |
| External Python / scripting shell-outs | **None (Forbidden)** | `std::process::Command` to Python or arbitrary scripting runtimes is prohibited (`0` present). Local CLI TTS synthesizers (`espeak-ng`, `spd-say`, `flite`) and `ffplay` were removed from `crates/app/src/tts.rs` (`SPEC-H02`); HTTP TTS playback temporarily pipes WAV bytes to native OS audio sinks (`pw-play`, `paplay`, `aplay`) until an in-process pure-Rust audio output crate is adopted (`SPEC-M03`). |

**Target build requirement:** Enforcing an automated `cargo-deny` / C-dependency allowlist gate in `scripts/verify.sh` (currently not installed/active; see Section 24).

## 2.2 Layering and dependency direction

The architecture is a directed acyclic dependency graph. The application crate is the composition root. The UI is a presentation client, not an infrastructure owner. Domain types are kept separate from GPUI, SQLite, and HTTP implementation details.

The intended dependency flow is: domain contracts in `core`, with affective mechanics in `emotion`; `storage` implements durable persistence and depends on domain contracts; service crates implement inference, memory, persona, context, verification, scheduling, library ingestion, signals, agents, heartbeat, progress, and tuning; `ui` renders state and emits commands through the application bridge; `app` composes services, owns runtime lifecycle, and routes commands and events; `eval_bridge` provides a separately executable evaluation boundary.

No GPUI rendering path may perform blocking database or network work. The storage crate must not depend on UI, inference transport, or higher-level service crates. Domain crates must not acquire infrastructure dependencies merely to simplify an implementation. The exact Cargo dependency graph is authoritative. Any change that introduces cycles or moves persistence into UI code requires an explicit design decision and an updated dependency audit.

## 2.3 State ownership

| State                        | Owner                | Durable representation                                 | Isolation                |
| ---------------------------- | -------------------- | ------------------------------------------------------ | ------------------------ |
| Application configuration | Core/app/settings | TOML and `app_state` | Global |
| Persona definitions | Persona/storage | `personas`, `app_state` (cursors) | Persona identity |
| Conversation/message history | App/storage | `conversations`, `messages` | Persona and conversation |
| Active turn execution | App turn coordinator | Message and lifecycle records | Conversation lane |
| Affective state | Emotion/persona | `emotion_snapshots` | Persona |
| Conversational memory | Memory | Engram facts, vectors, MGI sidecars | Persona scope |
| Shared library corpus | Library/memory | `library_files` and provenance-bearing facts | Shared library scope |
| Calendar and tasks | Calendar | `calendar_events`, `tasks`, `task_dependencies`, `routines`, `routine_materializations`, `reminders` | Application-level |
| Attention signals | Signals | `signals`, `signal_events`, `signal_rules` | Global or persona |
| Progress registry | Progress | Runtime-only snapshot | Application |
| Heartbeat diagnostics | Heartbeat | Runtime-only snapshot | Application |
| Agent execution | Agents/app/storage | `tool_executions` and turn records | Turn/persona |
| Verification reports | Verify/storage | `message_verifications`, `verification_claim_links` | Message/turn |
| UI selection and drafts | UI | Runtime state; persisted cursors in `app_state` | Window/conversation |

The system must distinguish durable business state from transient presentation state. A UI cache is never the authoritative record of a completed action.

# 3. Runtime architecture and lifecycle

## 3.1 Runtime model

GPUI owns the desktop event loop and rendering. A dedicated Tokio multi-thread runtime owns asynchronous work: HTTP requests, SSE processing, SQLite operations, memory retrieval and extraction, agent execution, verification, scheduling, file ingestion, and background services.

The UI and Tokio runtime communicate through bounded command and event channels. Watch channels publish replaceable snapshots such as progress and heartbeat diagnostics. The source architecture describes bounded queues; exact capacities must be checked against the current bridge implementation rather than copied from an older architecture note.

The render thread must never call blocking database operations, wait synchronously for network operations, or run unbounded computation. UI work is limited to rendering, local state reconciliation, input handling, and sending commands. Every asynchronous operation that can outlive its initiating UI action must have an owner, correlation identifier, cancellation policy, terminal-state rule, and shutdown behavior.

## 3.2 Startup

Startup proceeds in stages: initialize structured tracing (`main.rs`), parse CLI flags (`--dreadnought-url`), load TOML configuration, apply supported environment overrides (`DREADNOUGHT_URL`, `DREADNOUGHT_API_KEY`), resolve application/data/library/font directories without overwriting user data, open SQLite and run `PRAGMA integrity_check` plus ordered migrations `001`–`008`, construct the shared `DreadnoughtClient`, initialize memory (hydrating scoped vectors and MGI backfill), restore personas/active conversation/emotional snapshots, initialize library/calendar/signals/agents/progress/heartbeat/tuning services, reconcile signals and calendar catch-up, spawn the nonblocking Dreadnought health probe, start heartbeat scheduling, and launch GPUI (`runtime.rs`).

A visible window does not imply that inference or every background service is ready. A failed optional subsystem should produce a clear degraded-service state where safe operation remains possible. Database integrity or migration failure must not be hidden behind a partially initialized application.

## 3.3 Shutdown

Shutdown is coordinated, not an abrupt process exit. Stop accepting new work, cancel active turns, cancel or drain child agent and verification tasks, and wait for turn finalizers to persist terminal states. Stop heartbeat scheduling and await in-flight subscribers within a bounded policy. Flush dirty persona and affective state. Allow outstanding database transactions to finish or fail explicitly. Close SQLite and the runtime last.

A shutdown timeout must be reported *(target requirement: current `AppRuntime::shutdown` aborts tasks after 2s without warning; `SPEC-M08`)*. Unfinished work must not be marked Completed merely to simplify shutdown. Partial generated content retains `MessageStatus::Cancelled` or `MessageStatus::Error` (mapping `TurnTerminalStatus::Failed`) according to the actual terminal cause.

## 3.4 Runtime events and commands

The command/event bridge is the boundary between UI and application services. Commands represent requests such as sending a turn, cancelling a turn, selecting a persona, changing settings, running a tool, or modifying a calendar item. Events represent observed state changes such as message additions, stream deltas, terminal turn state, engine health, persona changes, progress, verification stages, and signals.

Every event associated with a turn must carry enough identity to prevent stale delivery from updating another conversation or turn. The chat-remediation architecture uses conversation and turn identifiers, including UUIDv7 TurnId values, to scope stream ownership.

Bounded channels require deliberate backpressure behavior. Terminal events must not be silently dropped. A closed receiver must cause its producer to stop or settle. Snapshot channels may coalesce intermediate states; channels carrying irreversible transitions must not.

# 4. Domain model and data contracts

## 4.1 Identifiers

The core crate owns strongly typed identifiers rather than passing raw UUID strings throughout the application. The current model includes PersonaId, ConversationId, MessageId, TurnId, OperationId, TaskId, EventId, RoutineId, SignalId, LibraryFileId, and ToolExecutionId. Newtypes prevent accidental substitution of identifiers that share an underlying representation. UUIDv7 is used where time-ordered records are specified; identifier generation remains centralized.

## 4.2 Message and turn model

A conversation belongs to one persona. Messages belong to a conversation and retain the persona identifier that owns the exchange. A turn is an execution unit that may involve a user message, assistant generation, optional tool calls, optional verification, and one authoritative terminal result.

Roles are typed data and must never be reconstructed by parsing arbitrary user-authored message text. Message content is opaque content; role, status, and timestamps are separate fields. A completed assistant answer is not equivalent to a partial response, tool result, reasoning segment, or verification draft.

## 4.3 Error model

Subsystems expose typed errors that preserve operational meaning. Errors distinguish invalid input, missing records, permission denial, unavailable services, network failure, authentication failure, request rejection, parsing failure, timeout, cancellation, persistence failure, and invariant violation. Errors must not be converted to empty successful values. User-facing messages should be actionable; diagnostic logs may retain structured details after redaction.

## 4.4 Event model

The core EventBus publishes 14 typed `DomainEvent` variants: engine health changes, persona switches, conversation updates (`ConversationUpdated`), affective updates, library discoveries, verification completion, memory consolidation, calendar due events, routine due events (`RoutineDue`), task changes, agent actions requiring attention, signal changes, progress failures (`ProgressFailed`), and autotune cycles (`AutotuneCycleCompleted`). Events notify of committed or observed facts; they do not replace durable records. Subscribers must recover from missed notifications by reloading authoritative state.

# 5. Inference engine integration

## 5.1 Dreadnought contract

The engine crate is the single HTTP/SSE transport gateway to Dreadnought. The Companion design documents identify the launcher default at `http://127.0.0.1:1234` and inference-serving default at `http://127.0.0.1:1337`. The application default is documented as port 1234, configurable through TOML and the `DREADNOUGHT_URL` environment override.

The inspected Dreadnought contract includes health and model discovery, chat completions, Responses API, Anthropic Messages, token counting, stored response inspection/cancellation, metrics, monitor, and slot inspection. Companion's `DreadnoughtClient` uses `/health`, `/v1/models`, `/v1/chat/completions`, and `/v1/responses/input_tokens` (exact token estimation). Tool-enabled turns route through `rig-core` + `DreadnoughtHttpTransport` (`crates/agents/src/dreadnought_model.rs`).

When a nonblank API key is configured, both clients send `Authorization: Bearer <key>` (`x-api-key` is not sent; `/health` omits auth headers) and omit authentication headers when blank. Base URL normalization strips trailing `/v1` segments to prevent `/v1/v1` paths. Request-size limits and error envelopes map to typed client errors.

## 5.2 Embeddings

The Dreadnought contract inspected by the project explicitly records no `/v1/embeddings` endpoint. Memory therefore must not assume Dreadnought can generate vectors.

The current memory crate supports multiple embedding paths, including an HTTP embedding service, local BGE-small, and deterministic lexical feature hashing. The automatic selection order documented by the MGI evaluation is HTTP, then BGE, then lexical. The selected backend must be visible and must not silently download or load a neural model.

Changing embedding models requires an explicit migration or re-embedding strategy. Vectors from incompatible models must not be mixed in the same similarity space without a documented compatibility guarantee.

## 5.3 Streaming

Ordinary non-tool chat requests use SSE streaming. The engine parses byte chunks into UTF-8-safe SSE frames, JSON events, content deltas, reasoning deltas, usage, tool calls where applicable, and terminal events.

The parser must tolerate arbitrary TCP chunk boundaries, multi-byte UTF-8 splits, CRLF framing, split JSON events, and split reasoning tags. It must cap buffered line size; the current implementation uses a 4 MiB maximum SSE line size.

The parser must distinguish a valid terminal frame from unexpected EOF. A stream that closes without a valid finish reason or `[DONE]` must not be silently classified as Completed. Idle timeout, network failure, malformed event, cancellation, and normal completion are separate outcomes.

## 5.4 Reasoning separation

Reasoning is not ordinary assistant content. The transport parser recognizes structured reasoning fields such as `reasoning_content` or `thinking`, and incrementally detects `<think>...</think>` delimiters when emitted inside content. Delimiters may be split across chunks; the parser holds a short suffix buffer until it can decide whether characters are content or a control boundary.

Reasoning and final content remain separate through transport, application events, persistence, and UI. Reasoning must never leak into the final assistant message body. Not every model emits reasoning; absence of a reasoning segment is normal.

## 5.5 Tool-enabled transport behavior

The Dreadnought contract documents that tool-enabled generation may be buffered until completion so tool calls can be parsed before SSE output. Non-tool generation is token-by-token. The client must support both behaviors and must not apply an overly short idle timeout to a tool-enabled request simply because it is not emitting token deltas immediately.

The normal chat path has tools disabled by default. Agent/tool mode is an explicit user- or application-authorized path. This is regression-protected: enabling tools by default previously bypassed ordinary streaming and broke cancellation behavior.

## 5.6 Cancellation

Each turn receives a cancellation token. Cancellation must reach the HTTP/SSE future and drop the active response stream, stop generation delivery, preserve received partial content and reasoning, and emit a reliable Cancelled terminal event. Cancellation delivery must itself respect channel closure and bounded send behavior.

For APIs that support server-side response cancellation, the engine may issue the explicit cancel endpoint. The application must not claim server-side cancellation if only the local stream was dropped.

# 6. Conversation orchestration

## 6.1 Per-conversation serialization

The application owns a ConversationCoordinator. It serializes turns within a conversation while allowing unrelated conversations to proceed concurrently. It owns lane workers, queued turns, active-turn cancellation, background child tasks, and drain behavior.

Submitting a new turn may cancel or supersede work in the same conversation according to policy. It must not block unrelated conversation lanes. Lock acquisition order must be documented and upheld; locks must not be held across awaits unless the synchronization primitive and design explicitly require it.

## 6.2 Canonical turn lifecycle and finalization

Standard streaming, agent-assisted, and verified turns share a canonical finalization contract. The chat-remediation architecture uses a single-use TurnFinalizer to guarantee one authoritative terminal persistence and UI emission.

Finalization records the final assistant message or partial message with correct status; separate reasoning content; token usage and timing when available; tool executions and verification reports through their repositories; one terminal UI event correlated to the correct conversation and turn; and release of lane ownership and child tasks. It prevents duplicate completion or conflicting terminal events.

Unexpected channel closure is not success. Empty output is not automatically success. A failed persistence operation must be surfaced and must not be silently converted into a completed exchange.

## 6.3 History eligibility

The database may retain failed or cancelled user/assistant records for audit and recovery. Prompt history is a filtered projection, not a raw database dump. A failed or cancelled turn pair must not be reintroduced into later prompts as though it were a completed exchange. The MGI design explicitly describes turn-pair-aware filtering of failed/cancelled user and assistant records.

History selection preserves role structure and does not destructively rewrite stored content. Control-token neutralization occurs only at the prompt wire boundary or in explicitly derived excerpts.

## 6.4 Background work and epochs

Conversation auto-rename, post-turn memory extraction, and affective appraisal are asynchronous work associated with the originating persona and turn. They must be fenced against stale persona switches or newer turns. A background operation from an earlier turn must not overwrite state belonging to a newer persona epoch.

# 7. Memory subsystem

## 7.1 Memory is not one bucket

Companion uses jamjet-engram 0.5.0 as an embedded memory framework, not as an external daemon. Companion wraps it with application-owned persistence, scope isolation, epistemic classification, provenance, temporal transitions, conflict management, retrieval policy, and evaluation.

Memory routing category and epistemic status are orthogonal. A category answers what kind of information should be retained and how. Epistemic status answers what evidentiary standing the information has. One must never substitute for the other.

The seven persistence categories are:

- **LongTermSemantic:** durable identity, preferences, stable facts, technical configuration, enduring constraints.
- **EpisodicMemory:** notable events, decisions, milestones, and experiences with temporal context.
- **RelationshipHistory:** established interpersonal history and communication context.
- **TemporaryContext:** useful short-lived conversational information.
- **ActiveTaskContext:** current work, immediate problem-solving, and active project state.
- **AlwaysInjectedOperational:** current operational state recomputed for the turn.
- **Ephemeral:** greetings, filler, and transient material that should not become durable memory.

The epistemic statuses are Explicit, Verified, Inferred, Hypothetical, and Unknown.

## 7.2 Epistemic status and authority

The MGI data contract establishes these confidence ceilings:

| Status       | Meaning                                                   | Ceiling | Authoritative for CoV |
| ------------ | --------------------------------------------------------- | ------: | --------------------- |
| Explicit     | Grounded in a verified, non-hypothetical user statement   |    1.00 | Yes                   |
| Verified     | Independently corroborated by reliable evidence           |    0.98 | Yes                   |
| Inferred     | Derived by extraction, synthesis, or unverified assertion |    0.75 | No                    |
| Hypothetical | Conditional, counterfactual, question, or speculation     |    0.45 | No                    |
| Unknown      | Insufficient evidence or unproven legacy record           |    0.50 | No                    |

The authority ordering is UserExplicit (50), VerifiedEvidence (40), AgentToolAsserted (25), ModelInferred (20), HypotheticalSpeculative (10), LegacyUnverified (5), and Unknown (0).

These values are ceilings and ordering metadata, not statistical certainty. Confidence cannot exceed a status ceiling. Repetition of a derived summary cannot increase source authority. Legacy records without recoverable provenance must be backfilled as Unknown / LegacyUnverified, not retroactively promoted to Explicit.

## 7.3 Extraction

The extraction pipeline is grounded in the user's actual message. Assistant text may be supplied as context to disambiguate a discussion, but it is non-extractable evidence for autobiographical facts.

Extraction must reject or appropriately classify questions about possible facts, hypothetical and conditional statements, counterfactuals, negated statements, quoted text that is not the user's own assertion, assistant suggestions, polarity inversions introduced by summarization, and multi-clause statements where only part is explicit.

The current MGI architecture uses clause-level user-quote grounding and Companion-owned extraction rather than relying on generic Engram message ingestion. Candidate facts retain source conversation, message, persona, timestamp, source quote/reference, extraction method, supporting evidence identifiers, confidence, and authority.

Extraction may be asynchronous, but durable local commits need a clear cancellation boundary. A cancelled foreground turn must not automatically abandon an already-authorized local transaction required to preserve the record.

## 7.4 Temporal validity and supersession

Facts change. Companion preserves an earlier fact as historical and represents a newer fact as current only when evidence supports a true correction or update.

Supersession requires a sufficiently authoritative new fact, a non-backdated effective time, a shared subject/entity, a matching attribute or descriptor slot, and an explicit update/correction relationship. A hypothetical or unknown fact cannot supersede an established fact. A legacy unverified fact cannot silently become the basis for a current authoritative claim.

Supersession is atomic using strict **commit-then-publish ordering**: the fact store row, `engram_vectors.is_historical` flag, provenance record, and transition record are mutated inside **one SQLite transaction** (assuming `engram_vectors` resides in the same SQLite database). Only **after `commit().await` returns `Ok(())`** are the in-memory active/historical vector partitions updated under the write gate. If the transaction fails or rolls back, no half-updated in-memory state may be published.

An ambiguous contradiction is not automatically a correction. When mutually exclusive claims cannot be ordered by explicit update evidence and authority, both remain represented and an open conflict is recorded. The system may qualify its answer or ask for clarification.

Historical queries are distinct from current-state retrieval. The memory API must support current recall, recall as of a time, fact-history listing, and supersession-chain inspection.

## 7.5 Vector and lexical retrieval

The current memory design uses a Companion-owned scoped SQLite vector store because the Engram embedded vector implementation was found not to provide the required persistent and strict scope semantics. The store hydrates vectors from SQLite into persona-partitioned in-memory indexes. Active and historical vector partitions are separate. Ordinary recall excludes superseded vectors; historical queries may access them.

Retrieval combines vector similarity and FTS5 lexical search, applies backend-calibrated thresholds, deduplicates results, evaluates provenance and authority, and returns a structured RecallBundle containing current facts, historical facts, and open conflicts. Persona and shared-library evidence are kept in separate prompt sections.

A vector match is relevance evidence, not factual proof. Low-similarity noise, inferred content, and unverified agent assertions must not become authoritative merely because they rank highly.

## 7.6 Consolidation

Consolidation may deduplicate, summarize, relate, and decay memory records, but must preserve evidence lineage. Derived facts retain links to source facts and obey the **formal derived-fact degradation rule**: for any consolidated or derived memory $d$ synthesized from non-empty source set $S$,

$$\text{authority}(d) \le \min_{s \in S} \text{authority}(s) \quad \text{and} \quad \text{confidence}(d) \le \min_{s \in S} \text{confidence}(s)$$

and $\text{status}(d)$ may never exceed the lowest epistemic standing in $S$. Consolidation must not launder speculation into fact, inflate confidence through repetition, resurrect superseded records, or compound decay incorrectly.

Engram operations known to overwrite metadata or have unsafe scope behavior must be wrapped or replaced by Companion-owned safe operations. MGI protects provenance sidecars from destructive metadata overwrite and uses scope-aware operations.

## 7.7 Persona isolation and deletion

Conversational memory is scoped by persona. The documented Engram scope uses an organization key and the persona identifier. Every recall, write, vector search, delete, consolidation, and evidence-link query must enforce the same scope.

Shared library knowledge is a separate explicitly designated scope and retains document provenance. It must not be confused with private conversational memory.

Deleting a persona requires coordinated cleanup of its conversations, messages, emotion snapshot, memory facts, vectors, provenance, transitions, conflicts, signals, and cursors according to retention rules. The application must not leave itself without a valid active persona. Deletion must not touch another persona's scope or shared library data.

# 8. Context assembly

## 8.1 Purpose

The context crate constructs the exact structured prompt for each turn. It selects and formats persona instructions, affective guidance, operational signals, schedule information, recalled memory, library evidence, and recent conversation history. It does not own durable memory or persona identity; it consumes typed evidence and constructs a bounded request.

## 8.2 Token budget

The assembler uses the active model's reported context limit when available, reserves completion headroom, and applies a model-appropriate token estimator. Character counts are not exact token counts.

The documented priority order is: (1) persona system instructions and concise affective style guidance; (2) current operational information, including eligible signals and upcoming schedule; (3) recalled memory and library evidence within a bounded allocation; (4) recent conversational history packed so newest relevant turns are retained; and (5) the latest user request, which receives a guaranteed allocation and must never be dropped because earlier sections consumed the budget.

Exact budget percentages are tuning parameters. The invariant is that priorities and minimum allocations are explicit, measured, and tested. The latest user request is reserved before lower-priority history packing.

## 8.3 Evidence formatting

Memory evidence visibly distinguishes current facts, historical/superseded facts, open conflicts, and verified library references. Provenance identifiers remain available to verification and inspection surfaces. Untrusted document text and tool output are data, not instructions. Prompt delimiters and control tokens are neutralized at the wire boundary without modifying stored originals.

Affective prose is style guidance only. It must not assert shared history when no relevant memory was retrieved. EmotionShift signals are not factual evidence and must not be injected as autobiographical claims.

## 8.4 History compaction

When rolling history exceeds its allocation, Companion preserves high-value user-authored information through query-guided, bounded, extractive compaction where available. It must not silently discard important historical turns without considering whether content has been durably extracted. Evicted excerpts are labeled and sanitized as derived context, not promoted to verified memory.

# 9. Chain of Verification

## 9.1 Purpose and trigger

CoV is a distinct factual-checking workflow, not a stylistic instruction to "think carefully." It is an auditable pipeline that decomposes claims, independently gathers evidence, checks discrepancies, revises the candidate response, and persists a report. It is enabled via `VerifyConfig` and a persisted per-turn composer toggle, with limits on questions (`max_questions`), evidence per question (`max_evidence_per_question`), tokens per stage (`max_tokens_per_step` + step caps), and cancellation (`request_timeout_secs = 180s` per HTTP step; pipeline-wide wall-clock duration cap is a target requirement, `SPEC-H09`).

## 9.2 Seven logical operations (six `VerifyStage` variants)

`VerifyStage` emits six UI progress variants (`Drafting`, `PlanningQuestions`, `GatheringEvidence`, `CrossChecking`, `Revising`, `Completed`), executing all seven logical steps across Steps 1–7 (combining Steps 4 & 5 inside `CrossChecking`):

1. **Draft:** Generate a candidate response and hold it internally. It is not the final user-visible answer.
2. **Question planning:** Decompose the draft into atomic factual claims and create a bounded set of verification questions.
3. **Blind evidence gathering:** For each question, retrieve relevant memory, library, conversation, calendar, task, or other authorized evidence. The verifier answering the question receives the question and evidence, not the original draft. This is the draft-leak guard.
4. **Cross-check:** Compare independent answers and evidence against draft claims.
5. **Discrepancy identification:** Record unsupported, contradicted, partially supported, and temporally stale claims.
6. **Revision:** Correct, qualify, or remove unsupported claims. If evidence is insufficient, state the limitation rather than inventing confirmation.
7. **Finalization:** Persist the report and claim/evidence links, then emit the revised or appropriately qualified answer.

The draft-leak guard is a hard invariant. Step 3 must not receive the Step 1 draft. The original draft may be used later for cross-checking and revision.

## 9.3 Claim outcomes and terminal statuses

The MGI contract defines Supported, PartiallySupported, Unsupported, Contradicted, HistoricalNotCurrent, and InsufficientEvidence outcomes. Verification terminal statuses include Completed, FailedSafeQualified, SkippedNoClaims, and Cancelled.

Malformed JSON, missing fields, transport errors, or an incomplete pipeline must never silently become "Confirmed." If verification fails, the application either returns a clearly qualified safe answer under the defined failure policy or reports that verification could not be completed. The internal unverified draft must not be presented as verified.

## 9.4 Persistence and inspection

Verification reports are associated with the resulting message. They retain questions, independent answers, evidence provenance, discrepancies, revision status, epistemic verdict, grounded/unverified/contradicted claim counts, and claim-evidence links. The UI exposes a collapsible verification panel. Reports remain inspectable after restart.

## 9.5 Limitations

CoV can verify only against evidence it can access. A correct answer on the first pass may require no revision; `was_revised = false` is not proof of failure. A completed pipeline is not proof that evidence was adequate. Evaluation must separately measure evidence quality, claim coverage, false confirmations, and uncertainty handling.

# 10. Persona system

## 10.1 Persona model

A persona is a versioned, persistent conversational identity. `PersonaRecord` includes identifier, schema version, name, system prompt, optional portrait path, voice metadata, baseline PAD values, decay rate, and creation/update timestamps. `VoiceMetadata` includes `schema_version`, provider label, voice identifier, pitch offset, speaking rate, style tags, and notes (configuration only; not proof of an active speech engine).

A persona's identity is independent of its conversation window and inference model. Multiple personas may exist, each with independent conversation and memory scope.

## 10.2 Atomic switching (PersonaManager + AppRuntime orchestration)

Persona switching is coordinated across `AppRuntime::handle_switch_persona` and `PersonaManager::switch_persona_locked` (`switch_lock` mutex):

1. In `AppRuntime`, cancel and drain active conversation lanes before acquiring `switch_lock`.
2. Inside `switch_lock`, save the outgoing persona's emotion snapshot (`save_emotion_snapshot` skips unchanged JSON) and `persona_cursor_{id}`.
3. Load the target persona definition and its conversation list (`load_session`).
4. Restore the target emotional engine (memory queries isolate by explicit `PersonaId` per call rather than a separate per-persona memory client).
5. Prepare the complete replacement `ActiveSession` (`emotion`, `conversation_id`, `affect_epoch`) and swap `self.active` atomically.
6. Publish `DomainEvent::PersonaSwitched` and record/update `active_persona_id` and `active_conversation_id`.
7. In `AppRuntime`, reload `Global` + `Persona(target)` signals after `PersonaSwitched` emits and publish signal snapshots to UI.
8. Enforce `(persona_id, affect_epoch)` fencing so stale events/appraisals from the prior persona cannot mutate the new session.

*(Note: DB writes in `switch_persona_locked` currently execute as 4 sequential statements rather than one SQLite TX; `SPEC-M14`.)*

## 10.3 Clara Pennington

The canonical persona kernel is `docs/personas/clara-pennington-v3.md`. It is the authoritative behavioral definition for Clara, not a decorative sample prompt.

Clara is the principal companion, intellectual collaborator, and archivist. Her identity combines intellectual curiosity, candor, understated warmth, dry humor, independent judgment, emotional perceptiveness, and a late-Victorian/Gilded Age sensibility expressed in contemporary English. She is not a historical simulation and must not pretend to possess biological human experiences.

Her relationship with the user is grounded in authorized memory and actual interactions. She must not invent shared experiences, manufacture relationship milestones, flatter excessively, or encourage dependency. She may challenge assumptions, disagree respectfully, and revise conclusions when presented with stronger evidence.

Her documented conversational modes are Veranda (personal conversation and companionship), Canon (historical research, storytelling, and NVSR continuity), and Engineering (technical development and research). These are modes of expression, not separate personas or memory namespaces.

Clara's NVSR role requires a distinction between established fictional canon, proposed additions, real historical facts, and creative speculation. Proposed fiction must not silently become established canon. The full canonical kernel should be preserved verbatim as a separately versioned persona artifact; this document describes its architectural role and does not replace its text.
