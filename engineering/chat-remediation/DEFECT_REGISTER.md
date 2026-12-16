# Chat System Defect Register (`C-01` – `C-15`)

- **Baseline SHA:** `012e9c6af8d3c250c8331c635e7333e818c26728`
- **Status Legend:** `CONFIRMED` | `REPRODUCED` | `IN PROGRESS` | `VERIFIED`

| ID | Sev | Category | Affected Files | Status |
|---|---|---|---|---|
| C-01 | CRIT | Turn Concurrency | `crates/app/src/{turn_coordinator,turn_runner,commands_conv,runtime}.rs` | VERIFIED (`chat_remediation_e2e`, `chat_remediation_concurrency` 5/5) |
| C-02 | HIGH | History Sanitization | `crates/context/src/{assembler,history}.rs`, `crates/agents/src/runner.rs`, `turn_runner.rs` | VERIFIED (`chat_history_contract_tests`, `chat_remediation_e2e`) |
| C-03 | CRIT | Turn Finalization | `crates/app/src/{turn_lifecycle,turn_runner,agent_runner,verify_runner}.rs`, `crates/verify/src/pipeline.rs` | VERIFIED (`chat_remediation_e2e`, `chat_remediation_concurrency`) |
| C-04 | HIGH | Post-Turn & Persona Epoch | `crates/app/src/{turn_coordinator,agent_runner,emotion_appraisal}.rs`, `crates/persona/src/manager_emotion.rs` | VERIFIED (`emotion_epoch_tests`, `chat_remediation_e2e`) |
| C-05 | CRIT | UI Event Ownership | `crates/ui/src/{bridge,chat/*}.rs`, `crates/core/src/ids.rs` | VERIFIED (`chat_stream_ownership_tests`, `chat_remediation_concurrency`) |
| C-06 | MED | Inference Request Params | `crates/engine/src/client.rs`, `crates/app/src/emotion_appraisal.rs` | VERIFIED (`chat_remediation_e2e`, `contract_server`) |
| C-07..C-10 | HIGH | Regression Coverage | `crates/app/tests/*`, `crates/ui/tests/*` | VERIFIED (`chat_remediation_{e2e,concurrency}`, `chat_stream_ownership_tests`) |
| C-11 | HIGH | Prompt User Starvation & DB Swallow | `crates/context/src/assembler.rs`, `crates/app/src/turn_runner.rs` | VERIFIED (`chat_history_contract_tests`, `chat_remediation_concurrency`) |
| C-12 | CRIT | Fail-Open Stream Default | `crates/app/src/{turn_runner,turn_lifecycle}.rs` | VERIFIED (`chat_remediation_e2e`, `chat_remediation_concurrency`) |
| C-13 | MED | Stage/Recovery/Affect Bugs | `crates/ui/src/chat/state.rs`, `crates/app/src/{emotion_appraisal,turn_runner}.rs` | VERIFIED (`chat_stream_ownership_tests`, `chat_remediation_e2e`) |
| C-14 | HIGH | Auto-Rename & Flush Races | `crates/app/src/{settings_store,subscribers}.rs`, `crates/ui/src/chat/state.rs` | VERIFIED (`chat_stream_ownership_tests`, `chat_remediation_concurrency`) |
| C-15 | HIGH | SSE Cancel Drop & Shutdown Drain | `crates/engine/src/sse.rs`, `crates/app/src/{runtime,turn_coordinator}.rs` | VERIFIED (`chat_transport_tests`, `chat_remediation_{e2e,concurrency}`) |

---

## Detailed Records

### C-01 — Unawaited Conversation Turn Cancellation & Concurrent Generations
- **Affected:** `crates/app/src/turn_runner.rs:51-55`, `commands.rs:139-146,368-372,417-421,455-467`
- **Root Cause:** `dispatch_send_message` cancels `prev.cancel` synchronously and spawns a detached Tokio task immediately without awaiting previous turn persistence/cleanup. Rapid messages or immediate send-after-cancel run concurrently on the same conversation.
- **Proposed Correction:** Per-conversation `ConversationCoordinator` (`Mutex<LaneState> + Notify`) serializing turns per conversation cleanly while permitting concurrent independent conversations.
- **Verification / Repro:** `chat_remediation_e2e` & `chat_remediation_concurrency` (Step 6–7).

### C-02 — Destructive `sanitize_assistant_history()` & Agent Context Bypass
- **Affected:** `crates/context/src/assembler.rs:279-307`, `crates/agents/src/runner.rs:136-147`, `turn_runner.rs:204,250`
- **Root Cause:** Heuristic `.find("\nuser\n")`, `.find("\nassistant\n")`, `.find("<|im_end|>")`, and unclosed `<think>` truncation destroy legitimate assistant markdown/code/examples; meanwhile `to_rig_history(&prior_turns)` bypasses `ContextAssembler` budgeting and wire safety completely.
- **Proposed Correction:** Canonical history module (`crates/context/src/history.rs`) preserving legitimate `\nuser\n`/`\nassistant\n`/mid-message `<think>`, stripping only well-formed leading legacy `<think>...</think>`, neutralizing ChatML tokens at the wire boundary across all roles, and feeding canonical history into `to_rig_history_from_prompt`.
- **Verification / Repro:** `crates/context/tests/chat_history_contract_tests.rs`.

### C-03 — Inconsistent Turn Finalization & Non-Cancellable Agent/CoV Paths
- **Affected:** `turn_runner.rs`, `agent_runner.rs`, `verify_runner.rs`, `crates/verify/src/pipeline.rs`, `crates/agents/src/runner.rs`
- **Root Cause:** Three runners reimplement completion, DB persistence (with `let _ =`), UI events, and stream cleanup independently. Agent/CoV skip turn telemetry; CoV `recall_for_turn`/`emit_stage`/Step 7 lack cancel checks; cancelled partial tool runs leave UI stale.
- **Proposed Correction:** Affine `#[must_use]` `TurnFinalizer` (with `Drop` guard) shared by all three runners, checking DB persistence `Result`s, recording uniform telemetry, and cancelling/draining forwarders cleanly.

### C-04 — Global `bg_cancel` & Missing Persona/Epoch Guard on Post-Turn Appraisal
- **Affected:** `turn_runner.rs:56-62`, `agent_runner.rs:208-292`, `emotion_appraisal.rs:24-84`, `crates/persona/src/manager.rs:308-351`
- **Root Cause:** Global `bg_cancel` kills Conversation A's background pipeline whenever Conversation B sends a message (`preempt_background_on_send`), while `apply_external_appraisal` has no persona ID or epoch check, letting delayed LLM appraisals mutate newer turns or switched personas.
- **Proposed Correction:** Per-conversation tracked `bg_tasks` (respecting `preempt_background_on_send` for single-GPU protection) plus `affect_epoch` on `PersonaManager` (incremented on persona switches and affect mutations, NEVER on 1Hz `tick_active_emotion`).

### C-05 — Missing Event Identity (`conversation_id`/`turn_id`) & Stale UI Reconciliation
- **Affected:** `crates/ui/src/bridge.rs:259-340`, `crates/ui/src/chat/{state,view}.rs`
- **Root Cause:** Stream events carry only `message_id`. Background conversations drop deltas/tools on thread switch; stale `Hydrated` arriving after `StreamFinished` permanently wedges `MessageStatus::Streaming`; `MessageAdded` lacks dedup; `StreamError` banners leak across threads.
- **Proposed Correction:** Add `TurnId` (`crates/core/src/ids.rs`), thread/turn-scoped `UiEvent`s with authoritative final payloads, and `ChatStreamState` (`crates/ui/src/chat/stream_state.rs`) making `Hydrated` + terminal events commutative.

### C-06 — Observable Inference Request Correctness
- **Affected:** `crates/engine/src/client.rs`, `crates/app/src/emotion_appraisal.rs`
- **Root Cause:** Verify sampling parameters, penalties, stop sequences, and `max_completion_tokens` drive observable mock Dreadnought behavior across standard, agent, and CoV requests.

### C-07..C-10 — Missing E2E & Concurrency Regression Suites
- **Affected:** `crates/app/tests/*`, `crates/ui/tests/*`
- **Root Cause:** No deterministic E2E tests for rapid bursts, concurrent conversations, thread switches mid-stream, stale `Hydrated`, agent/CoV cancel, DB persistence failures, or post-turn epoch rejection.

### C-11 — Prompt Starvation of Latest User Turn & Swallowed DB Error
- **Affected:** `crates/context/src/assembler.rs:138-235`, `crates/app/src/turn_runner.rs:111-115`
- **Root Cause:** Priority 1–3 can consume `100%` of `sys_text_budget` leaving `remaining_history_budget == 0`, silently dropping the latest user message; `turn_runner` calls `list_messages(...).unwrap_or_default()`.
- **Proposed Correction:** Reserve minimum user-turn budget before packing P1–P3; propagate `list_messages` errors cleanly to `StreamError`.

### C-12 — Fail-Open `MessageStatus::Completed` Default on Stream Close
- **Affected:** `crates/app/src/turn_runner.rs:340-396`
- **Root Cause:** `final_status` initializes to `Completed`; if `rx` closes unexpectedly without an explicit terminal event, an aborted/cancelled stream is recorded as `Completed` and triggers extraction.
- **Proposed Correction:** Fail-closed `Option<TurnTerminalStatus>` mapping unexpected channel close to `Cancelled` (if cancelled) or `Failed`.

### C-13 — Stale CoV Stage, Recovery Cancel-as-Error & Pre-Affect Prose
- **Affected:** `crates/ui/src/chat/state.rs:103-118`, `crates/app/src/{emotion_appraisal,turn_runner}.rs`
- **Root Cause:** `verify_stages` never cleared on `StreamCancelled`/`StreamError`; cancel during empty-content recovery becomes `Error`; `ContextAssembler` receives pre-affect `emotion_prose`.

### C-14 — Auto-Rename Hijack, `ConversationsUpdated` Active Flip & Flush Race
- **Affected:** `crates/app/src/{settings_store,subscribers}.rs`, `crates/ui/src/chat/state.rs:66-72`
- **Root Cause:** `maybe_auto_rename_conversation` calls `select_conversation` + `Hydrated` mid-background turn; `ConversationsUpdated` mutates `self.active_conversation`; `StateFlushSubscriber` writes stale `active_conversation_id` outside `switch_lock`.

### C-15 — SSE Cancel Drop Under Backpressure & Un-Drained Shutdown
- **Affected:** `crates/engine/src/sse.rs:39-43,72-83`, `crates/app/src/runtime.rs:465-480`
- **Root Cause:** `sse.rs` uses `try_send(Cancelled)` (dropped when 128-slot channel is full) and awaits `tx.send()` without `cancel` select or line-size cap; `AppRuntime::shutdown` drops `cmd_loop_handle` and closes SQLite before draining active lanes or `bg_tasks`.
