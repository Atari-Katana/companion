# Architectural Decisions & Independent Review Log (Phase 8)

- **Baseline SHA:** `012e9c6af8d3c250c8331c635e7333e818c26728`
- **Reviewers:** Review A (Senior Rust Architect, subagent `18e0b0a0`) & Review B (Adversarial Programming Bug Reviewer, subagent `4e984545`)

---

## AD-01: Per-Conversation `ConversationCoordinator` (`Mutex<LaneState> + Notify`)
- **Problem:** `turn_runner.rs` previously cancelled `ActiveStreamState` synchronously and spawned a detached task immediately without awaiting cleanup, while sharing a global `bg_cancel` token.
- **Initial Proposal vs. Review Disagreement:**
  - *Initial draft:* Per-conversation FIFO `mpsc::channel` draining into a lane worker.
  - *Review B Objection:* An opaque FIFO queue fails when `M1, M2, M3` arrive rapidly (`M2` isn't cancelled, wastes an LLM turn), fails on `CancelGeneration` (`M2` starts AFTER user clicked Stop!), and races on `DeleteConversation` (`M2` runs against a deleted thread). Review A concurred and also warned about global `preempt_background_on_send` protection on single-GPU Dreadnought plus `Vec<(Token, JoinHandle)>` tracking.
- **Approved Resolution:**
  - Use `Mutex<LaneState> + Notify` per `ConversationId` (`crates/app/src/turn_coordinator.rs`).
  - `pending: VecDeque<QueuedTurn>` stores each unstarted submission with its own `TurnId`, `persona_id`, `cancel`, and `superseded: bool`.
  - On `SendMessage`: cancel `active_turn`, mark queued `pending` turns `superseded = true`, push new `QueuedTurn`. When the lane pops a `superseded` turn, it persists + emits the `user_msg` (never silently dropping user input!) and skips LLM execution.
  - On `CancelGeneration`: cancel `active_turn` AND clear/cancel unstarted `pending` turns.
  - On `DeleteConversation` / `SwitchPersona` / `DeletePersona` (`can_delete` only) / `AppRuntime::shutdown`: mark `closed = true`, clear `pending`, remove lane(s) from `lanes`, drop map lock BEFORE `.await`, cancel active + all `bg_tasks`, and await all handles with a bounded 3s timeout (`abort()` fallback).
  - Lock hierarchy is strictly `coordinator.lanes -> lane.state` (one-way, never held across `.await`).
  - Honor `tuning.pipeline.preempt_background_on_send` across `bg_tasks` when sending a foreground turn so background memory extraction never starves local single-GPU Dreadnought TTFT.

## AD-02: Affine `TurnFinalizer` & Fail-Closed Lifecycle
- **Decision:** Introduce `#[must_use] TurnFinalizer` (`crates/app/src/turn_lifecycle.rs`) shared across standard, agent, and CoV runners.
- **Review A & B Refinements Adopted:**
  - Consumes `self` on `finalize(TurnOutcome)` so double-finalization is impossible at compile time, AND implements `Drop` so an unexpected early return or panic emits `StreamError` rather than leaving SQLite/UI wedged in `Streaming`.
  - Fail-closed terminal determination in `turn_runner.rs` (no default `Completed`): unexpected stream termination selects `Cancelled` if `cancel.is_cancelled()` else `Failed`.
  - Checks `repo.update_message_completion` `Result`: DB write failure downgrades to `StreamError` and skips `StreamFinished` and post-turn pipeline so UI and SQLite never diverge.
  - Bounds `event_tx.send(...)` in `TurnFinalizer` and `forwarder`/`stage_fwd` against `cancel` / `shutdown` and a 500ms timeout so a full UI channel (`512`) can NEVER deadlock `cancel_and_drain_*` or `AppRuntime::shutdown()`.

## AD-03: Canonical History & Wire-Only ChatML Neutralization
- **Decision:** Replace `sanitize_assistant_history()` (`assembler.rs:279-307`) with `crates/context/src/history.rs`.
- **Invariants:**
  1. Stored `MessageRecord.content` in SQLite is never mutated for prompt escaping.
  2. `\nuser\n`, `\nassistant\n`, code blocks, and unclosed/mid-body `<think>` are preserved verbatim. Only well-formed leading legacy `<think>...</think>` blocks (when `reasoning_content` is absent/empty) are stripped.
  3. At wire conversion only, `<|im_start|>`, `<|im_end|>`, `<|endoftext|>` across `system`/`user`/`assistant`/`tool` messages have `<|` neutralized to `<\u{200B}|` (fast zero-alloc path when absent). `ChatRequest.stop` remains untouched.
  4. Reserve minimum budget for the latest completed user turn (`min(latest_user_cost, total_budget / 2)` when `total_budget >= 10`) BEFORE packing Priority 1–3 into `sys_text_budget`, keeping total `estimated_tokens <= hard_budget`.
  5. Strip all leading orphaned `assistant` turns (`while`) if a `user` turn follows, then recompute `retained_history_turns` and `history_tokens`.
  6. Feed `ContextAssembler`'s budgeted, neutralized non-system history into Rig (`to_rig_history_from_prompt`), eliminating the raw unbounded SQLite bypass in agent/CoV turns.

## AD-04: Commutative UI Stream State & Scoped `UiEvent`s
- **Decision:** Add `TurnId` (UUIDv7 in `companion-core`) and carry `conversation_id` + `turn_id` + authoritative final fields (`final_content`, `final_reasoning`, `token_count`) on `UiEvent` streaming/terminal/verification variants.
- **Review A & B Refinements Adopted:**
  - `StreamError` keeps `conversation_id: Option<ConversationId>` and `turn_id: Option<TurnId>` so non-turn global errors still display banners, while background conversation errors do not hijack the active conversation banner.
  - `VerificationReportReady` keeps `turn_id: Option<TurnId>` for SQLite hydration (`commands.rs:92`).
  - `ConversationsUpdated` carries `persona_id: PersonaId` and NEVER mutates `self.active_conversation` (`state.rs:71` removed); `maybe_auto_rename_conversation` uses `persona_mgr.rename_conversation` instead of `select_conversation` + `Hydrated`.
  - `ChatStreamState` (`crates/ui/src/chat/stream_state.rs`) tracks `in_flight: HashMap<ConversationId, InFlightStreamState>` (buffering live deltas, `verify_stage`, and `ToolExecutionRecord`s across thread switches) AND bounded `recently_terminal: HashMap<MessageId, TerminalMessageSnapshot>` (cap 256) so stale `Hydrated(Streaming)` arriving after `StreamFinished` upgrades deterministically instead of wedging the composer.
  - `MessageAdded` deduplicates by `MessageId`; terminal events reconcile matching `message_id` in `self.messages` even for superseded turns, while removing `in_flight[cid]` only when `state.turn_id == event.turn_id`.

## AD-05: Persona `affect_epoch` Separation from 1Hz Emotion Tick
- **Disagreement Resolved:** Review B flagged that reusing `dirty_seq` (which increments on 1Hz `tick_active_emotion()`) would reject 100% of real post-turn LLM appraisals (`> 1s` RTT). Review A independently flagged the exact same constraint.
- **Resolution:** Dedicated `affect_epoch: u64` on `ActiveSession` incremented ONLY on `switch_persona_locked`, `delete_persona` active change, `apply_user_affect*`, and `apply_external_appraisal*` — NEVER on `tick_active_emotion()`. Stale delayed appraisals from older turns or switched personas are dropped atomically inside `apply_external_appraisal_for_persona`. Also remove the racy `active_conversation_id` write in `StateFlushSubscriber`.

## AD-06: Module Decomposition Plan for 500-Line Compliance
- Extract `crates/context/src/history.rs` from `assembler.rs`
- Extract `crates/persona/src/manager_emotion.rs` from `manager.rs`
- Extract `crates/ui/src/chat/stream_state.rs` from `state.rs` / `view.rs`
- Extract `crates/app/src/turn_lifecycle.rs` & `turn_coordinator.rs` from `turn_runner.rs`
- Extract `crates/app/src/commands_conv.rs` from `commands.rs`
- Extract `crates/app/src/runtime_init.rs` from `runtime.rs`
