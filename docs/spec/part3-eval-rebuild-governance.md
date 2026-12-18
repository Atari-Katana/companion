# Companion — Master Design Specification (Part III: Evaluation, Rebuild Plan, Governance & Appendices)

**Parent Document:** [MASTER_DESIGN_SPECIFICATION.md](../../MASTER_DESIGN_SPECIFICATION.md)  
**Previous:** [Part II — Services, UI, Persistence & Safety](part2-services-ui-persistence.md)  
**Reference tree SHA:** `8960a8039f6535ef8460fb6dfc9359986e06ab3a`

---

# 22. Observability and diagnostics

Every significant operation should expose structured telemetry: operation/turn/persona/conversation identifiers, stage, duration, terminal status, and error category. Sensitive payloads are redacted.

Diagnostics distinguish application process health, database health, inference server reachability and availability, active model discovery, heartbeat subscriber health, progress operations, memory backend selection and indexing state, library scan/ingestion state, signal evaluation, agent execution, verification stage/result, and performance timing under stated conditions.

A green UI indicator must correspond to an actual health result, not merely a successfully constructed client object.

# 23. Evaluation and acceptance

## 23.1 Evaluation modes

The repository's evaluation framework has three modes.

**Mode A — deterministic:** a local scripted Dreadnought-compatible HTTP/SSE server exercises orchestration, persistence, memory contracts, CoV isolation, affect mechanics, and context budgeting without live-model nondeterminism.

**Mode B — live inference:** a real Dreadnought server and model exercise actual extraction, recall, language behavior, emotional appraisal, and verification. Latency and nondeterminism must be accounted for.

**Mode C — stress:** bounded workloads exercise concurrency, cancellation, long sessions, persistence, and resource behavior.

A mock server proves the orchestration contract, not the cognitive ability of a real model. A successful live response proves one observed run, not general correctness. Results must be separated by mode and scenario.

## 23.2 Scenario coverage & Mode A dev-only boundary

The checked-in evaluation corpus at commit `8960a80` contains **152 YAML scenarios**: `120` base scenarios (`context: 20`, `conversation: 20`, `cove: 20`, `emotional: 20`, `integration: 15`, `memory: 25`) plus `32` MGI scenarios (`memory_grounding: 32`), all eligible for deterministic Mode A (`39` tagged `live`, `10` tagged `stress`).

The evaluation framework includes a Python runner (`evaluation/run.py`), recording HTTP/SSE mock/Mode-B proxy server (`evaluation/companion_eval/mock_dreadnought.py`), NDJSON execution bridge, assertions, scoring, persistence, and reporting. The Rust `companion-eval-bridge` binary exposes **46 NDJSON ops** (`start`, `shutdown`, 13 conv, 9 MGI, 22 cognitive) writing logs strictly to `stderr`; it currently links `companion-ui` only for `UiCommand`/`UiEvent` schema types and never initializes GPUI rendering.

**Dev-only boundary:** Shipping `app` and its 16 library crates contain zero Python, `eval_bridge`, or `mock_dreadnought` dependencies. The Python evaluation runner and mock server are external development/test tooling only.

## 23.3 Required metrics

At minimum, measure memory extraction precision and recall; retrieval precision and recall; supersession accuracy; temporal consistency; provenance retention; unsupported autobiographical claim rate; contradiction rate; inference-as-fact rate; appropriate uncertainty rate; memory-grounded answer accuracy; CoV detection and false-verification rates; turn completion/cancellation/failure correctness; empty-stream misclassification rate; persona isolation violations; context budget correctness and latest-user preservation; tool permission enforcement and execution-result integrity; calendar recurrence idempotency and timezone correctness; signal deduplication and scope isolation; UI event ownership and responsiveness; latency, throughput, memory use, and resource behavior under stated conditions.

No aggregate score should conceal a critical failure in a safety or correctness metric.

## 23.4 Repository-reported results and limitations

The MGI final report records deterministic improvement from 212 pass / 18 fail to 279 pass / 8 fail across 152 scenarios, with strong results reported for context, integration, and the MGI memory-grounding suite. It also records a live Qwen3.5-9B validation subset. Those are historical report-specific results, not a fresh test run performed while preparing this document.

The evaluation engineering final audit records a separate snapshot with Mode A running 120 of 120 scenarios and 214 pass / 13 fail assertions; Mode B running 29 scenarios with 60 pass / 11 fail / 1 partial assertions; and Mode C running 10 scenarios with 22 pass assertions. It identifies specific residual or then-observed defects in memory supersession, classifier gating, cancelled-turn history, context eviction, affect mutation on cancellation, and empty completion classification. Later MGI records report remediation of some related issues. The records are not perfectly synchronized, so the current main branch must be tested to determine which findings remain. This specification does not declare them all fixed solely because a later report exists.

The residual-risk register documents unavailable or incomplete coverage tooling, mutation tooling, supply-chain scanners, profiler availability, live GPU inference in some audit runs, interactive X11/Wayland automation, fuzzing, and multi-hour soak testing. No coverage percentage, security audit pass, or soak-test certification should be claimed without fresh evidence.

## 23.5 Acceptance gates

The repository's `scripts/verify.sh` defines eight gates in the documented engineering process: formatting, Clippy with warnings denied, library tests, integration tests, documentation checks, source/document line limit, placeholder detection, and complete build. The precise script is authoritative.

Passing these gates is necessary but not sufficient. A release candidate must also pass deterministic end-to-end lifecycle tests; persona switch and memory-isolation tests; turn cancellation and stream ownership tests; MGI extraction/retrieval/temporal/conflict tests; CoV draft-isolation and safe-failure tests; calendar recurrence/DST/idempotency tests; agent permission and tool lifecycle tests; Signals scope/lifecycle tests; UI state reconciliation and narrow-layout tests; a documented live-model subset; bounded concurrency and long-session stress; and backup/recovery and migration validation.

Tests are preserved when fixing code. A failing valid test is evidence of a defect or a mistaken test assumption that must be demonstrated, not a reason to delete the test.

# 24. Known discrepancies, residual risks, and decisions requiring verification

1. **Historical architecture documents are stale.** Some refer to sixteen crates and five migrations. The current workspace has eighteen crates and migrations 001–008.
2. **Legacy naming remains in records.** Earlier subsystem documents refer to beacons; current code and migration 007 use Signals.
3. **The implementation-status ledger is historical.** It describes an earlier phase-based project state and older migration count. It is not sufficient evidence of current correctness.
4. **Evaluation reports differ by snapshot.** MGI and evaluation audits report different scenario/assertion totals and different failure sets. A fresh run against the exact checked-out SHA is required.
5. **Embedding provider selection is environment-sensitive.** HTTP, BGE, and lexical fallback do not provide equivalent semantic quality. The active backend must be recorded with evaluation results.
6. **Live model behavior is nondeterministic.** Timing assumptions in tests must not confuse a slow post-turn pipeline with a failed durable commit.
7. **Voice scope is incomplete.** TTS is documented; complete STT is not established by the inspected repository.
8. **GUI automation is incomplete.** Headless GPUI tests do not replace compositor-level pointer, IME, accessibility, and visual testing.
9. **Security and coverage tooling have recorded gaps.** Do not claim CVE scanning, code coverage, or automated mutation coverage unless those tools are actually run.
10. **Long-duration soak and fuzz testing have recorded gaps.** Targeted tests are not equivalent to hours-long soak or systematic fuzzing.
11. **The latest evaluation worklist must be reconciled.** Re-run the exact current branch and classify each previously reported work item as fixed, reproduced, obsolete, or unresolved.
12. **Independent ten-discipline review completed and High findings remediated (`8960a80` + follow-up).** All 10 read-only specialist reviewers issued `APPROVE WITH RESERVATIONS` ([TEN_DISCIPLINE_CERTIFICATION.md](../../engineering/reviews/spec-review-8960a80/TEN_DISCIPLINE_CERTIFICATION.md)); Spec-vs-Code inaccuracies (`ort` ONNX removal, tool catalog count, `VerifyTuning`/duration limits, migration `002` summary) were reconciled, and all 8 High-severity Code-vs-Spec findings (`SPEC-H02`–`SPEC-H08`, `SPEC-H11`) were remediated with regression tests while Medium/Low items remain tracked in [FINDINGS_REGISTER.md](../../engineering/reviews/spec-review-8960a80/FINDINGS_REGISTER.md).

These are not reasons to abandon the architecture. They are explicit boundaries on what can honestly be claimed.

# 25. Rebuild plan

A rebuild proceeds in dependency order, with each phase producing compiling code, tests, and durable documentation before dependent work is accepted.

**Phase 0 — Repository and contract discovery.** Recover the Rust toolchain, workspace manifest, lockfile, Dreadnought API contract, dependency sources, persona kernel, migration history, and evaluation corpus. Establish a clean baseline and record exact source revisions. Resolve documentation contradictions before treating a historical note as normative.

**Phase 1 — Domain foundation.** Implement typed identifiers, domain models, errors, configuration schemas, domain events, epistemic status, authority tiers, verification outcomes, signal models, and tuning structures. Keep domain crates independent of GPUI, SQLx, and Reqwest.

**Phase 2 — Storage foundation.** Implement SQLite initialization, WAL configuration, foreign keys, busy timeout, integrity checking, migrations, repositories, transactions, and persistence tests. Include all eight migration semantics or a carefully reviewed equivalent sequence.

**Phase 3 — Inference transport.** Implement the shared Dreadnought client, URL normalization, authentication, health/model discovery, request types, typed errors, SSE framing, UTF-8 safety, reasoning separation, idle timeout, cancellation, and contract-server tests.

**Phase 4 — Runtime and conversation lifecycle.** Implement Tokio runtime, UI bridge, bounded channels, per-conversation coordinator, turn queue, cancellation, canonical finalizer, history eligibility, and restart recovery. Prove independent conversation concurrency and no stale UI event contamination.

**Phase 5 — Persona and affect.** Implement versioned personas, atomic switching, guarded deletion, per-persona affect engines, snapshot/restore, epoch fencing, and Clara's canonical kernel. Prove isolation across switch and restart.

**Phase 6 — Memory and MGI.** Integrate Engram; implement persistent scoped vectors; implement embedding selection; implement extraction grounding; implement provenance sidecars; implement temporal supersession and conflicts; implement current/historical recall; implement safe consolidation; and verify deletion and scope isolation.

**Phase 7 — Context assembly.** Implement classification, budget estimation, operational sections, evidence formatting, history filtering, query-guided compaction, control-token neutralization, and guaranteed latest-user allocation.

**Phase 8 — CoV.** Implement all seven stages, draft-leak guard, evidence-source adapters, claim outcomes, safe failure statuses, persistent reports, claim/evidence links, and UI progress events.

**Phase 9 — Library.** Implement stable metadata scanning, content hashing, decline/defer state, safe TXT/Markdown/PDF extraction, bounded resource handling, chunking, provenance, and progress integration.

**Phase 10 — Calendar and tasks.** Implement RRULE parsing, IANA timezones, DST policies, catch-up, idempotent routine materialization, task DAG, reminder lifecycle, and transactional event/task synchronization.

**Phase 11 — Signals.** Implement producers, scoped deduplication, salience, cooldowns, quiet hours, Focus Mode, lifecycle event history, reconciliation, and tool/UI actions.

**Phase 12 — Agents.** Integrate Rig over the shared engine client. Implement tool schemas, allowlists, permission checks, validation, execution budgets, cancellation, hooks, telemetry, durable results, and declined-file protection.

**Phase 13 — Heartbeat, progress, and autotune.** Implement isolated subscribers, diagnostics, bounded operation tracking, progress UI events, runtime tuning, and evidence-based benchmark workflows.

**Phase 14 — Desktop UI.** Implement chat, persona management, library, calendar/tasks, diagnostics, signals, progress window, Markdown, typography, responsive layouts, keyboard accessibility, and state reconciliation. Keep blocking work off the render thread.

**Phase 15 — Voice and optional capabilities.** Implement and test supported TTS providers. Treat STT as a separately scoped feature with explicit audio, privacy, and permission contracts. Do not imply a capability exists until its real implementation is integrated.

**Phase 16 — Evaluation and release.** Run deterministic, live, and stress modes; reconcile historical worklists; benchmark on recorded hardware; test migration/recovery; run all repository gates; inspect dependencies and security tooling; produce release artifacts and an auditable report.

Each phase has entry conditions, exit criteria, owner, regression tests, benchmark references where relevant, and a recorded decision. Parallel work is allowed only after interfaces and data contracts are stable.

# 26. Release and maintenance governance

The main branch must remain buildable and testable. Every change is associated with a documented problem, contract, or improvement. Defect remediation follows: reproduce; preserve a failing test; identify root cause; implement the smallest correct change; run targeted tests; run the complete verification script; and record the result.

Independent reviewers challenge proposals and implementations, not merely inspect the final diff. Reviewers must be able to reject work. The author of a fix must not be the only person certifying it. The repository's prior agent roster provides a precedent for an orchestrator, independent coding reviewer, adversarial bug reviewer, implementation specialist, verification engineer, and final certification auditor.

For the formal ten-discipline review, assign each discipline a genuinely independent agent with bounded scope and read-only access unless implementation is explicitly assigned. Each reviewer returns evidence, severity, reproduction path, affected contracts, and an explicit approve/reject decision. The orchestrator reconciles disagreements and maintains one findings register. No agent may claim to have run a test it did not execute.

A release record includes source commit, toolchain, operating system, build command, test command and output, evaluation mode and scenario set, model and inference-server revision for live tests, hardware, embedding backend, benchmark files, known limitations, and migration compatibility.

# 27. Rebuild acceptance checklist

A rebuild is not accepted merely because it compiles. It must demonstrate:

- [ ] A conversation survives restart with correct ordering and persona ownership.
- [ ] Two different conversations progress independently.
- [ ] Turns serialize within a conversation.
- [ ] A new turn cancels or supersedes prior work according to policy.
- [ ] Cancellation preserves partial output and produces Cancelled terminal state.
- [ ] Unexpected EOF and empty generation are not misclassified as success.
- [ ] Tool-enabled mode is explicit and does not disable ordinary streaming by default.
- [ ] Reasoning never leaks into final answer content.
- [ ] Persona switching is atomic and fences stale events.
- [ ] Persona deletion cleans only the intended scope.
- [ ] Memory extraction is grounded in user-authored evidence.
- [ ] Assistant speculation cannot become Explicit user memory.
- [ ] Hypothetical, negated, quoted, and interrogative content is classified correctly.
- [ ] Legacy memory is not silently promoted to authoritative status.
- [ ] Current recall excludes superseded facts.
- [ ] Historical recall reconstructs earlier state.
- [ ] Ambiguous contradictions remain conflicts until resolved.
- [ ] Provenance survives consolidation and restart.
- [ ] Vector search and deletion enforce persona scope.
- [ ] Shared library evidence remains distinct from conversational memory.
- [ ] Context preserves the latest user request.
- [ ] Failed/cancelled turn pairs are filtered from future prompt history.
- [ ] Untrusted content cannot override system/persona instructions.
- [ ] CoV Step 3 is blind to the initial draft.
- [ ] Malformed or failed CoV never silently returns Confirmed.
- [ ] Verification reports and claim links survive restart.
- [ ] Affective state is persona-scoped and cancellation-safe.
- [ ] Affect prose cannot assert nonexistent shared memories.
- [ ] Tool permissions are checked before execution.
- [ ] Tool outcomes are real, persisted, and accurately represented.
- [ ] Declined library files cannot be silently ingested.
- [ ] PDF limits and malformed documents fail safely.
- [ ] Calendar recurrence is idempotent across downtime catch-up.
- [ ] DST ambiguity and nonexistent times follow tested policies.
- [ ] Task dependency cycles are rejected.
- [ ] Event/task synchronization is transactional and loop-safe.
- [ ] Signals are deduplicated within scope and do not leak between personas.
- [ ] Heartbeat subscriber failures do not stop other subscribers.
- [ ] Progress operations always reach a terminal state.
- [ ] UI remains responsive during inference, ingestion, verification, and background work.
- [ ] Typography and font failures degrade safely.
- [ ] Shutdown drains active work and closes persistence cleanly.
- [ ] Deterministic, live, and stress results are reported separately.
- [ ] All repository verification gates pass.
- [ ] Known limitations and unresolved defects are documented.
- [ ] Independent review is completed and recorded.

# 28. Final architectural statement

Companion is the persistent application around a replaceable model. The model generates language; the persona defines the intended identity; the memory system preserves continuity; the epistemic layer determines what can responsibly be claimed; the context system selects what matters now; CoV tests factual claims against independent evidence; the affective system shapes tone; agents execute authorized actions; the library and calendar supply structured knowledge and practical context; Signals manage attention; heartbeat and progress services sustain operations; the UI exposes the system; storage preserves its history; and evaluation determines whether the whole arrangement behaves as specified.

The architecture succeeds only when these components cooperate without erasing one another's boundaries. Companion must remember without inventing, reason without pretending certainty, change without losing identity, act without bypassing permission, recover without falsifying completion, and remain useful when its inference model or desktop session changes.

That is the design to preserve if Companion must ever be built again from nothing.

---

## Appendix A — Primary repository authorities

The following files are the principal detailed authorities used to construct this specification and should remain synchronized with implementation:

- `Cargo.toml`, `Cargo.lock`, and `rust-toolchain.toml`
- `docs/architecture.md`, `docs/implementation-status.md`, `docs/FINAL-ENGINEERING-REPORT.md`
- `docs/decisions.md`, `docs/dependencies.md`, `docs/regressions.md`, `docs/optimization-journal.md`
- `docs/design/core-and-storage.md`
- `docs/design/dreadnought-contract.md`
- `docs/design/engine-transport.md`
- `docs/design/memory-engram.md`
- `docs/design/context-classifier.md`
- `docs/design/chain-of-verification.md`
- `docs/design/emotion-and-persona.md`
- `docs/design/agents-rig.md`
- `docs/design/library.md`
- `docs/design/calendar.md`
- `docs/design/signals.md`
- `docs/design/heartbeat-and-progress.md`
- `docs/design/ui-and-app.md`
- `docs/personas/clara-pennington-v3.md`
- `engineering/architecture/system-map.md`
- `engineering/architecture/dependency-graph.md`
- `engineering/architecture/behavioral-contracts.md`
- `engineering/audit/residual-risk.md`
- `engineering/governance/agent-roster.md`
- `engineering/governance/capability-report.md`
- `engineering/chat-remediation/DEFECT_REGISTER.md`
- `engineering/chat-remediation/FINAL_AUDIT.md`
- `engineering/mgi/ARCHITECTURE.md`
- `engineering/mgi/DATA_CONTRACT.md`
- `engineering/mgi/FINAL_REPORT.md`
- `engineering/mgi/FINAL_AUDIT.md`
- `engineering/mgi/PROBLEM_REGISTER.md`
- `engineering/mgi/TEST_RESULTS.md`
- `engineering/verification/`
- `evaluation/ARCHITECTURE_MAP.md`
- `evaluation/TEST_STRATEGY.md`
- `evaluation/run.py`
- `evaluation/companion_eval/`
- `crates/eval_bridge/`
- `evaluation/engineering/FINAL_AUDIT.md`
- `evaluation/engineering/KNOWN_LIMITATIONS.md`
- `evaluation/scenarios/`
- `scripts/verify.sh`
- `docs/benchmarks/`

## Appendix B — Source-grounding rule

When this document is revised, every statement about current implementation must be checked against the current source tree and tests. Every statement about observed test results must identify the exact commit, command, environment, and output. A design decision must be labeled as a requirement if it is not yet implemented. An unresolved issue remains visible until a reproducing test or documented reason for closure exists.

**End of specification.**
