# Design Spec: `crates/verify` — Chain of Verification (CoV)

## 1. Responsibilities & Boundaries
- Implements the 7-step Chain of Verification pipeline for turns where verification is toggled ON.
- Prevents hallucinated claims by verifying factual assertions independently against retrieved evidence (Engram facts, Library chunks, Conversation history, Calendar/Task data) **without** leaking the unverified draft to the verifier or final UI.
- Exposes real-time stage progress and full provenance metadata for the collapsible GPUI Verification Panel.

## 2. Configuration & Caps
- Per-turn UI toggle (`verify_enabled: bool`, default configurable in `VerifyConfig`).
- Hard caps to bound latency and token usage:
  - `max_questions: usize` (default `4`)
  - `max_evidence_per_question: usize` (default `5`)
  - `max_tokens_per_step: u32` (default `512`)
  - Respects turn `CancellationToken` at every step.

## 3. Seven-Step Pipeline (`pipeline.rs`)

1. **Step 1 — Internal Draft:** Generate candidate draft answer via `DreadnoughtClient::chat_complete` (held strictly internal in `VerificationSession`, NEVER rendered as final assistant message).
2. **Step 2 — Verification Question Planning:** Prompt Dreadnought (with `response_format: json_object`) to extract up to `max_questions` atomic factual verification questions targeting specific claims in the draft.
3. **Step 3 — Independent Evidence Gathering & Answering:** For each question:
   - Gather evidence snippets from `crates/memory` (Engram recall), `crates/library` (provenance-tagged documents), `crates/calendar` (tasks/events), and `crates/storage` (prior conversation turns).
   - Answer each question via Dreadnought using **only** the question + retrieved evidence (**never** passing the Step 1 draft in the prompt to prevent confirmation bias).
4. **Step 4 — Cross-Check Against Draft:** Prompt Dreadnought with `(draft, questions, independent_answers)` to compare every claim against independent evidence.
5. **Step 5 — Flag Unsupported Claims / Contradictions:** Emit structured `VerificationDiscrepancy { claim, expected_from_evidence, severity: Minor | Contradiction | Unsupported, evidence_refs }`.
6. **Step 6 — Revise Draft:** If discrepancies exist (or claims lack support), generate a revised response correcting/qualifying flagged claims; otherwise confirm draft.
7. **Step 7 — Emit Verified Final Response & Provenance:**
   - Persist `VerificationReport` to `message_verifications` in SQLite.
   - Stream/emit the verified final answer into the chat UI + attach the `VerificationReport` to the collapsible GPUI Verification Panel.
   - If `discrepancies.len() > 0`, publish `DomainEvent::VerificationCompleted { message_id, discrepancy_count }` so Attention Beacons can optionally signal reviewable discrepancies.

## 4. UI Progress & Provenance Model
```rust
pub enum VerifyStage {
    Drafting,
    PlanningQuestions,
    GatheringEvidence { question_idx: usize, total: usize },
    CrossChecking,
    Revising,
    Completed,
}
```
Each stage updates a `watch::Sender<VerifyProgress>` consumed by the chat turn card while generating, and stores `VerificationReport` (`questions`, `answers`, `evidence_provenance`, `discrepancies`, `was_revised`) in SQLite for inspection across restarts.
