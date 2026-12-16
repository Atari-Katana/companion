# Companion Evaluation Strategy

## 1. Evaluation Principles
- **Test Actual Outcomes, Never Stubs:** Python drives the real compiled Rust `companion-eval-bridge` (`AppRuntime`), real SQLite WAL storage, real `jamjet-engram` vector/fact/graph stores, real `atrium-emotion` state machines, real `ContextAssembler`, and real HTTP/SSE wire exchanges.
- **Explicit Mock vs. Live Separation:** Mode A/C talk to a local OpenAI-compatible mock Dreadnought HTTP/SSE server (`mock_dreadnought.py`) that records every inbound request payload so context assembly, CoV blind Step 3 draft exclusion, and prompt isolation are verified at the wire boundary. Mode B connects to a live `inference-serve` instance (optionally via a non-mutating pass-through recording proxy) and never falls back to mocks when live services are unavailable.
- **Isolation Guarantees:** Every scenario provisions a fresh temporary directory containing its own `companion.db`, `library/`, `fonts/`, and `artifacts/`. Production data directories (`~/.local/share/companion`, `~/library`) are never read or modified.
- **Honest Defect Surfacing:** Scenarios probe known hard cases (emotion lexicon coverage, memory contradictions vs updates, CoV false-premise detection, cancelled-turn side effects, classifier boundaries, context truncation of old facts). Failures are captured with full evidence into `DEFECT_REGISTER.md` and prioritized `WORKLIST.md`; production code is NOT modified to inflate scores.

## 2. Execution Modes
| Mode | Inference Backend | Focus | Pass Criteria & Disclaimers |
|---|---|---|---|
| **Mode A (`deterministic`)** | Scripted local HTTP/SSE mock Dreadnought (`127.0.0.1` ephemeral port) | API contracts, turn lifecycle, SQLite & Engram persistence across real process restarts, CoV draft isolation, PAD trajectory/epoch checks, Context budget/sanitization, cross-system integration | Explicitly labeled `MOCKED_INFERENCE` for generation quality checks; proves real Rust subsystem logic & wiring |
| **Mode B (`live`)** | Real Dreadnought (`inference-serve`) + local model (`Qwen3.5-9B-nvfp4.inference`) | True end-to-end cognitive behavior: real multi-turn recall, CoV error detection & revision, live PAD LLM appraisal, real JSON extraction into Engram | Records exact model ID, `/v1/models` metadata, sampling/timeouts, and distinguishes subsystem behavior vs LLM response quality |
| **Mode C (`stress`)** | Deterministic fast/burst local mock (bounded iteration & wall-clock caps) | Rapid submissions, concurrent conversations, mid-stream cancel + immediate replacement, 100-turn truncation, repeated CoVe runs, multi-restart continuity | Enforces strict timeout, iteration caps, and leak/contamination checks |

## 3. Scoring Model
Each assertion inside a scenario evaluates to one of `PASS`, `FAIL`, `PARTIAL`, `SKIPPED`, `BLOCKED`, or `INCONCLUSIVE`.
- **Weights:** `critical = 5`, `high = 3`, `medium = 2`, `low = 1`.
- **Points:** `PASS = 1.0 * w`, `PARTIAL = 0.5 * w`, `FAIL = 0.0`. `SKIPPED`, `BLOCKED`, and `INCONCLUSIVE` are excluded from `weighted_executed_points` and reported explicitly.
- **Capability Score:** `weighted_pass_points / weighted_executed_points * 100`.
- **Insufficient Evidence Gate:** If a capability executes fewer than 3 assertions or `< 40%` of its planned assertions (due to `SKIPPED`/`BLOCKED`), its status is flagged `INSUFFICIENT EVIDENCE`.
- **Critical Failure Invariant:** Any failed `critical` assertion adds an explicit `CRITICAL_FAILURE_FLAG` regardless of numeric average.

## 4. Suite Targets (Minimum 120 Scenarios)
| Suite | Target Scenarios | Primary Evaluation Dimensions |
|---|---:|---|
| `conversation` | 20 | Multi-turn continuity, entity/pronoun resolution, corrections, topic shift/resumption, isolation (Copperfield/Ashbourne), streaming/cancel/EOF/error/rapid-submit lifecycle, restart durability |
| `memory` | 25 | Creation (New Victoria Short Line Railway corpus), classifier gating, recall precision/recall, update propagation (`2 -> 3 platforms`), contradiction detection, persona isolation, rollback/deletion non-resurrection, consolidation, budget formatting |
| `cove` | 20 | Claim types, false-premise detection, blind Step 3 draft exclusion audit, malformed JSON resilience, draft non-leakage on error/cancel, user pressure resistance, CoVe ON vs OFF delta, Engram/SQLite report persistence |
| `emotional` | 20 | 10-emotion lexicon + PAD rubric accuracy, multi-turn trajectory & recovery, restart persistence, neutral turn stability, heartbeat decay/longing, stale appraisal epoch rejection, cancelled turn affect, persona switch & continuity |
| `context` | 20 | Multi-source assembly, 4-tier priority order, below/at/above budget truncation, huge single message, latest-user reservation, status filtering, literal `\nuser:`/`\nassistant:` + ChatML safety, `<think>` handling, classifier taxonomy |
| `integration` | 15 | Scenarios A–H across Conversation, Memory, CoVe, Emotion, Context + Mode C bounded stress workloads + Live end-to-end cognitive loop |
