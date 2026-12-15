# Wave 2 Proposal & Implementation Contract: Engine, Agents & Verify (`ISS-010`..`ISS-013`)

## 1. Issue IDs & Metadata
| ID | Wave | Sev | Priority | Confidence | Subsystem |
|---|---|---|---|---|---|
| `ISS-010` | W2A | HIGH | P1 | CONFIRMED | `engine` / `app` |
| `ISS-011` | W2A | HIGH | P1 | CONFIRMED | `agents` |
| `ISS-012` | W2A | CRIT | P0 | CONFIRMED | `verify` / `app` |
| `ISS-013` | W2A | HIGH | P1 | CONFIRMED | `agents` / `app` / `beacons` |

Pre-fix reproduction log: [wave2-eav.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave2-eav.md).

## 2. Executive Summary & Scope
Hardens Dreadnought HTTP/SSE transport & reasoning separation (`companion-engine` + `EngineHealthProbeSubscriber`), fixes Rig adapter URL/auth/cancellation (`companion-agents`), eliminates silent CoV verification bypasses, starvation, and tool/verify mutual exclusion (`companion-verify` + `crates/app`), and enforces cross-persona beacon authorization, non-redacted tool error feedback, in-flight SQLite finalization, completed-only Rig history, and strict argument validation (`companion-agents` + `companion-beacons` + `crates/app`).

## 3. Root Cause Analysis (RCA)
- **`ISS-010` (`crates/engine/src/{client.rs, reasoning_parser.rs}`, `crates/app/src/subscribers.rs`)**:
  1. `drive_sse_stream` (`client.rs:255, 289`) uses a `String` line buffer fed via `String::from_utf8_lossy(&bytes)`, corrupting multi-byte UTF-8 sequences (e.g., `"🚀"`) split across TCP chunks into U+FFFD, and drops a trailing non-`\n`-terminated SSE line at EOF.
  2. TCP EOF (`client.rs:316-317`) unconditionally emits `Ok(StreamEvent::Finished { finish_reason })` even when neither `[DONE]` nor `finish_reason` was observed.
  3. `chat_stream` (`client.rs:224-236`) omits an HTTP response-header `.timeout(...)` and runs `parse_http_error(resp)` outside `cancel.cancelled()`. Inside `drive_sse_stream` (`L263-264, L310, L351, L378, L403`), `tx.send(...).await` ignores `Err` (continuing to read after `rx` drops) and can block on cancel if `rx` is full/dropped.
  4. `handle_sse_json` (`client.rs:328`) uses `val.get("error")` without filtering `!err.is_null()`, aborting valid OpenAI streams containing `"error": null`.
  5. `ReasoningStreamParser` (`reasoning_parser.rs:29-108`) assumes `<think>` opens thinking; prompt-prefilled `</think>answer` without `<think>` leaks reasoning + `</think>` into `ParsedSegment::Content`.
  6. `chat_complete` (`client.rs:169`) checks `msg.get("reasoning_content")` only, dropping `msg.get("thinking")`.
  7. `normalize_root` (`client.rs:406-409`) strips `/v1` once (`http://host/v1/v1` leaves `/v1`), is private, and `build_chat_body` (`L427`) forwards blank `""` `model_id`.
  8. `EngineHealthProbeSubscriber::timeout` (`subscribers.rs:46-48`) is `3s` despite `connect_timeout_secs: 5` and two sequential probes (`health` + `list_models`).
- **`ISS-011` (`crates/agents/src/dreadnought_model.rs`)**:
  1. `build_dreadnought_model` (`L202-203`) appends `/v1` onto `cfg.base_url.trim_end_matches('/')`, producing `/v1/v1/chat/completions` 404 when `base_url` ends with `/v1`.
  2. `L204-211` fabricates `"dreadnought-local"`, sending `Authorization: Bearer dreadnought-local` when `api_key` is `None`/blank.
  3. `L191-200` does not trim blank `model_override`/`cfg.model_id` and awaits `client.list_models()` without `cancel` or deadline.
  4. `send` `LazyBody` (`L127-128`) and error-status `resp.bytes().await` (`L120, L158`) omit `cancel`; `send_streaming` (`L170-174`) uses `.take_until(cancel.cancelled())`, silently ending the stream instead of yielding an error on cancel.
- **`ISS-012` (`crates/verify/src/pipeline.rs`, `crates/app/src/{verify_runner.rs, turn_runner.rs}`)**:
  1. `complete_step` (`pipeline.rs:416`) discards `json_mode`, never setting `response_format: {"type":"json_object"}`, and uses `max_tokens_per_step` (`512`) for Step 1/6 without guarding empty `resp.content` on reasoning exhaustion.
  2. `cross_check` (`L342-345`) uses `serde_json::from_str(...).unwrap_or(empty)` — fenced JSON (e.g. ```` ```JSON ````), prose, or malformed JSON silently produces `0` discrepancies and `was_revised = false` on hallucinated drafts.
  3. `plan_questions` (`L214-228`) treats valid `{"questions": []}` identically to empty/invalid output, injecting blind `"Verify all specific factual claims in the draft."`.
  4. `answer_question_blindly` (`L237-262`) fills all `cap` slots with Engram facts first, starving `app_data_evidence` and `recent_history`. `verify_runner.rs:63, 108` passes empty `app_data_evidence: String::new()` and skips post-turn Engram extraction (`let _ = &args.memory;`).
  5. `revise_draft` (`L390-401`) drops the original user prompt and persona system prompt.
  6. `turn_runner.rs:163-220` short-circuits `if verify_enabled { ... return; }` before checking `tools_enabled`, silently disabling all 17 tools whenever verification is ON.
- **`ISS-013` (`crates/agents/src/{tools/*.rs, hook.rs, runner.rs}`, `crates/app/src/agent_runner.rs`)**:
  1. All 17 tools use `.map_err(ToolExecutionError::from_error)` which redacts model-visible output to `"the tool failed"`.
  2. `Beacons{Acknowledge,Snooze,Resolve}Tool` (`tools/beacons.rs:154-323`, `runner.rs:214-216`) lack `persona_id` and transition any persona's private beacon UUID.
  3. `AgentExecutionService::run_turn` (`runner.rs:235-245`) returns early on cancel/timeout without finalizing `hook` `in_flight` records, stranding `ToolExecutionStatus::Running` in SQLite.
  4. `to_rig_history` (`runner.rs:130-141`) omits `m.status == MessageStatus::Completed`, replaying `Error`/`Cancelled`/`Streaming` messages.
  5. Arg validation gaps: `task_list` ignores invalid `status`, `beacons_list_active` ignores invalid `scope`, `task_set_status`/`task_create`/`library_list`/`memory_store` use case-sensitive/untrimmed matching, `calendar_create_event` forwards untrimmed `timezone`/`rrule` (including blank `rrule`).
  6. `beacons_create` ignores `EmitOutcome.should_toast`, and `agent_runner.rs:128` passes `toast_beacon: None`.
  7. `sanitize_args_json` (`hook.rs:37`) returns raw unredacted text when JSON parsing fails.

## 4. Supporting Evidence
Pre-fix tests in [repro_wave2_engine.rs](file:///home/davidjackson/companion/crates/engine/tests/repro_wave2_engine.rs) (6/6 failed), [repro_wave2_agents.rs](file:///home/davidjackson/companion/crates/agents/tests/repro_wave2_agents.rs) (6/6 failed), and [repro_wave2_verify.rs](file:///home/davidjackson/companion/crates/verify/tests/repro_wave2_verify.rs) (5/5 failed), recorded in [wave2-eav.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave2-eav.md).

## 5. Existing Behavior vs. Desired Behavior
| Issue | Existing Behavior | Desired Behavior |
|---|---|---|
| `ISS-010` | `String` lossy SSE buf; EOF emits `Finished`; `"error": null` aborts; `</think>` leaks; drops `thinking`; single `/v1` strip; 3s probe | `Vec<u8>` SSE buf in `sse.rs` + EOF flush & premature EOF error; `!err.is_null()`; header timeout + cancelable error body + drop-safe/non-blocking `tx`; `new_thinking()` + pre-tag `</think>` handling; `thinking`; `pub normalize_root_url`; trimmed `model_id`; 8s probe |
| `ISS-011` | Appends `/v1` blindly; fake `dreadnought-local` auth; uncancellable `list_models`/body/errors; silent cancel stream end | Uses `normalize_root_url`; `Auth::OptionalBearer` + strip empty `"Bearer "`; trimmed `model_id` + cancelable `list_models`; cancel errors in `send`/`send_streaming`/error reads |
| `ISS-012` | Ignores `json_mode`; Step 4 parse failure -> 0 discrepancies; `{"questions":[]}` -> blind fallback; Engram starves `app_data_evidence`; no `app_data_evidence`/extraction in `verify_runner`; verify disables tools | Sets `response_format`; string-aware `extract_json_object` + null defaults + error on Step 4 parse failure; empty `questions` skips blind QA; reserves slots for `app_data_evidence` + `recent_history`; passes schedule+beacons + runs Engram extraction; higher Step 1/6 cap + empty guard; 2-msg Step 6 retaining `"Revise the draft"`, prompt & persona; `tools + verify` via `verify_draft` |
| `ISS-013` | `from_error` -> `"the tool failed"`; cross-persona beacon transition; cancel leaves `Running` in SQLite; history includes `Error`; loose args; no `beacons_create` toast; raw malformed JSON | Explicit non-redacted `ToolExecutionError` constructors; `with_persona(...)` scope check on beacon tools; `finalize_in_flight` (`try_send`) on cancel/timeout; `Completed`-only history; strict trimmed case-insensitive args; `AgentRunResult.toast_beacons` propagation; malformed JSON redacted |

## 6. Proposed Technical Correction
1. **`ISS-010` (`crates/engine/src/{client.rs, sse.rs, reasoning_parser.rs, lib.rs}`, `crates/app/src/subscribers.rs`)**:
   - Export `pub fn normalize_root_url(raw: &str) -> String` in `client.rs`/`lib.rs`, looping to strip trailing `/` and `/v1` suffixes cleanly. Trim/filter blank `model` IDs in `build_chat_body`, `subscribers.rs`, and `turn_runner.rs`.
   - In `chat_complete`: read `msg.get("reasoning_content").or_else(|| msg.get("thinking"))`.
   - In `chat_stream`: add `.timeout(Duration::from_secs(cfg.request_timeout_secs.max(5)))` on `.send()`, wrap `parse_http_error(resp)` in `tokio::select!` with `cancel.cancelled()`.
   - Extract `crates/engine/src/sse.rs` (`drive_sse_stream`, `handle_sse_json`, `flush_parser`, `emit_segment`) to keep `client.rs <= 500` lines: use `Vec<u8>` line buffer splitting on `b'\n'`, decode each complete line, flush trailing non-`\n`-terminated bytes at EOF, filter `!err.is_null()`, emit `Err(EngineError::Parse(...))` on EOF without `[DONE]` or `finish_reason`, exit immediately when `tx.is_closed()` or `send` returns `Err`, and use non-blocking `try_send` fallback in the `cancel` arm.
   - In `ReasoningStreamParser`: because `Content` mode emits tokens incrementally as they stream (preserving `handles_incomplete_lt_prefix_as_content_on_finish` on `"x <th"`), add `pub fn new_thinking() -> Self` starting in `ParserMode::Thinking` (for prompt templates prefilling `<think>`), AND in `ParserMode::Content` when `seen_tag_transition == false`, hold trailing prefixes of both `<think>` and `</think>`. If `</think>` arrives before any `<think>` (`seen_tag_transition == false`), emit any still-buffered prefix before `</think>` as `ParsedSegment::Reasoning`, strip `</think>`, set `seen_tag_transition = true`, and emit subsequent text as `ParsedSegment::Content`.
   - Set `EngineHealthProbeSubscriber::timeout` to `Duration::from_secs(8)` (aligned above `connect_timeout_secs = 5`).
2. **`ISS-011` (`crates/agents/src/dreadnought_model.rs`)**:
   - Use `companion_engine::normalize_root_url(&cfg.base_url)` for `api_base`.
   - Use `OpenAIConfig::new(api_key).with_auth(rig_core::providers::openai::wire::Auth::OptionalBearer)` with `""` when `cfg.api_key` is unset/blank; in `execute_request`, strip/omit empty `"Bearer "` `Authorization` headers when `cfg.api_key` is unconfigured/blank.
   - Trim/filter blank `model_override`/`cfg.model_id` and run `client.list_models()` inside `tokio::select!` with `cancel.cancelled()` and `Duration::from_secs(cfg.connect_timeout_secs.max(1).saturating_mul(2).max(5))`.
   - In `send` and `send_streaming`: race error-status `resp.bytes().await` against `cancel.cancelled()`, race `LazyBody` `resp.bytes().await` against `cancel.cancelled()`, and use `futures::stream::unfold` in `send_streaming` to yield `Err(http_client::Error::permanent(AgentError::Cancelled))` on cancel.
3. **`ISS-012` (`crates/verify/src/{pipeline.rs, helpers.rs, lib.rs}`, `crates/app/src/{verify_runner.rs, turn_runner.rs, agent_runner.rs}`)**:
   - Keep `VerifyTurnRequest` unchanged for struct-literal compatibility. Add `pub async fn verify_draft(&self, req: VerifyTurnRequest, draft: String, stage_tx: Option<mpsc::Sender<VerifyStage>>, cancel: CancellationToken) -> Result<VerificationOutcome, VerifyError>` on `VerificationPipeline`, sharing Steps 2–7 with `verify_turn` and rejecting empty/whitespace `draft` with `VerifyError::EngineStep { step: "step1_draft", .. }`.
   - Extract `crates/verify/src/helpers.rs` (keeping `pipeline.rs <= 500` lines): case-insensitive fence stripping + balanced `extract_json_object` tracking JSON string literals (`"..."` and `\"` / `\\` escapes), null-defaulting serde deserializers (`null` arrays -> `[]`), and Step 3/6 formatting helpers.
   - In `complete_step`: set `response_format: Some(json!({"type": "json_object"}))` when `json_mode` is true; use `self.config.max_tokens_per_step.max(2048)` for `step1_draft`/`step6_revise` and `.max(512)` for JSON/QA steps; return `VerifyError::EngineStep` if `resp.content.trim().is_empty()`.
   - In `plan_questions`: return `Ok(Vec::new())` on valid `{"questions": []}` (clean confirmation without blind fallback); return `VerifyError::EngineStep` on unparseable Step 2 output.
   - In `cross_check`: NEVER return `0` discrepancies on parse failure; return `VerifyError::EngineStep { step: "step4_cross_check", ... }`.
   - In `answer_question_blindly`: reserve slots for `app_data_evidence` (1 slot when non-empty) and completed `recent_history` before capping Engram facts so `app_data_evidence` is never starved.
   - In `revise_draft`: preserve `"Revise the draft"` in `messages[0]["content"]` and the 2-message `[system, user]` layout while embedding the persona system prompt and original user prompt from `req.prompt_messages`.
   - Delegate combined `tools_enabled && verify_enabled` and `app_data_evidence` assembly into `verify_runner.rs`/`agent_runner.rs` (keeping `turn_runner.rs <= 500` lines):
     1. Build `app_data_evidence` from `schedule_block` + `beacons_block` (passed into both verify-only and tools+verify paths).
     2. When `tools_enabled && verify_enabled`, run `AgentExecutionService::run_turn` (streaming live `ToolExecutionUpdated` cards, persisting `ToolExecutionRecord`s, emitting UI refreshes and `toast_beacons`). Append ONLY tool execution summaries (`tool_name`, `sanitized_args_json`, `result_summary`/`error_text` — **NEVER** `agent_res.final_text`) to `req.app_data_evidence`, then call `pipeline.verify_draft(req, agent_res.final_text, ...)`.
     3. In `verify_runner.rs` on `Ok(outcome)`: run post-turn Engram extraction (`disambiguate_with_dreadnought` + `extract_turn_facts` + `MemoryFactsUpdated`).
4. **`ISS-013` (`crates/agents/src/{tools/*.rs, hook.rs, runner.rs}`, `crates/beacons/src/engine.rs`, `crates/app/src/agent_runner.rs`)**:
   - Keep `AgentServices` unchanged (no new fields on `AgentServices`). Pass an internal `toast_sink: Arc<Mutex<Vec<Beacon>>>` from `AgentExecutionService::run_turn` into `BeaconsCreateTool::with_toast_sink(...)` (keeping `BeaconsCreateTool::new` backward-compatible) and return `pub toast_beacons: Vec<Beacon>` on `AgentRunResult`, forwarded by `agent_runner.rs` to `emit_beacons_for_persona`.
   - Keep `Beacons{Acknowledge,Snooze,Resolve}Tool::new(beacons)` backward-compatible and add `pub const fn with_persona(persona_id: PersonaId, beacons: BeaconService) -> Self` (used in `runner.rs`). Add `pub async fn get_beacon(&self, id: BeaconId) -> Result<Option<Beacon>, BeaconError>` on `BeaconService`; enforce `BeaconScope::Global | BeaconScope::Persona(owner) if owner == pid` prior to `transition(...)`.
   - Replace every `ToolExecutionError::from_error` across all 17 tools with explicit non-redacted constructors (`invalid_args`, `not_found`, `rate_limited`, `refused`, `permission_denied`, `other(err.to_string())`).
   - Add `TelemetryPermissionHook::finalize_in_flight(&self, reason: &str)` using non-blocking `updates_tx.try_send(...)` + `tool_repo.upsert_execution(...)`, invoked on cancel/timeout/prompt error in `run_turn`.
   - Filter `to_rig_history` by `m.status == MessageStatus::Completed && !m.content.trim().is_empty()`.
   - Enforce strict trimmed case-insensitive arg validation in `task_list`, `beacons_list_active`, `calendar_create_event`, `memory_store`, `library_list`, `task_create`, `task_set_status`, and `beacons_create`; redact unparseable args in `sanitize_args_json` (`"[REDACTED: malformed JSON args]"`).

## 7. Affected Files, Functions & Line References
- `crates/engine/src/{client.rs, sse.rs, reasoning_parser.rs, lib.rs}`: `DreadnoughtClient`, `normalize_root_url`, `drive_sse_stream`, `handle_sse_json`, `ReasoningStreamParser::{new_thinking, push_content}`.
- `crates/agents/src/{dreadnought_model.rs, hook.rs, runner.rs, tools/*.rs}`: `build_dreadnought_model`, `DreadnoughtHttpTransport`, `sanitize_args_json`, `TelemetryPermissionHook::finalize_in_flight`, `to_rig_history`, `AgentExecutionService::run_turn`, 17 tools.
- `crates/beacons/src/engine.rs`: `BeaconService::get_beacon`.
- `crates/verify/src/{pipeline.rs, helpers.rs, lib.rs}`: `VerificationPipeline::{verify_turn, verify_draft, plan_questions, answer_question_blindly, cross_check, revise_draft, complete_step}`.
- `crates/app/src/{subscribers.rs, verify_runner.rs, turn_runner.rs, agent_runner.rs}`: `EngineHealthProbeSubscriber`, `run_verified_turn`, `dispatch_send_message`, `run_agent_turn`.

## 8. Architectural & Layering Implications
Strict unidirectional DAG preserved (`app` -> `agents`/`verify`/`engine`/`beacons`; `agents` -> `engine`/`beacons`/`calendar`/`library`/`memory`/`storage`/`core`; `verify` -> `engine`/`memory`/`core`). Zero new dependencies; `#![deny(missing_docs)]`, `#![forbid(unsafe_code)]`, and `<= 500` lines/file preserved across all new and edited files.

## 9. Performance & Resource Implications
- Exiting `drive_sse_stream` on dropped `rx` and non-blocking `try_send` on cancel/`finalize_in_flight` eliminates orphaned SSE tasks and cancel-path hangs.
- Skipping blind Step 3/4 when `plan_questions` returns `{"questions": []}` removes 2 unnecessary LLM + Engram calls per conversational turn.

## 10. Compatibility & Migration Implications
Zero SQLite migrations. `AgentServices`, `VerifyTurnRequest`, `Beacons{Acknowledge,Snooze,Resolve,Create}Tool::new`, and Step 6's 2-message `"Revise the draft"` contract remain 100% backward-compatible.

## 11. Regression Risks & Mitigations
- **Risk**: `ReasoningStreamParser` holding `</th` prefixes could break `"x <th"` incremental emission. **Mitigation**: Only reclassify `</think>` when `</think>` appears before `<think>` (`!seen_tag_transition`), plus explicit `new_thinking()` for prefilled templates.
- **Risk**: String braces inside JSON strings fooling `extract_json_object`. **Mitigation**: Track `in_string` + `escaped` state in the brace scanner.

## 12. Alternatives Considered & Rejections
- **Adding fields to `AgentServices` / `VerifyTurnRequest`**: Rejected because external integration tests construct struct literals directly.
- **Passing `agent_res.final_text` in `app_data_evidence`**: Rejected to preserve strict Step 3 blind verification isolation.

## 13. Testing Methodology
Pre-fix reproduction suites (`repro_wave2_engine.rs`, `repro_wave2_agents.rs`, `repro_wave2_verify.rs`) plus Stage B acceptance tests covering multi-chunk `new_thinking()`, dropped `rx`, `tools_enabled && verify_enabled` blind draft isolation, `beacons_create` toast propagation, strict arg rejections, malformed JSON redaction, and `./scripts/verify.sh`.

## 14. Acceptance Criteria
1. All 17 tests in `repro_wave2_engine`, `repro_wave2_agents`, and `repro_wave2_verify` pass.
2. Stage B acceptance tests verify: `ReasoningStreamParser::new_thinking()` multi-chunk `["internal ", "thought</th", "ink>answer"]`; dropped `rx` terminates `chat_stream`; `tools_enabled && verify_enabled` runs tools and verifies draft via `verify_draft` without leaking `final_text` into Step 3 evidence; `beacons_create` toast surfaces; malformed JSON args redact secrets; all 17 tools emit actionable errors; `EngineHealthProbeSubscriber::timeout() == 8s`.
3. `./scripts/verify.sh` passes 8/8 gates with zero files `> 500` lines.

## 15. Rollback Strategy
Self-contained within `engine`, `agents`, `verify`, `beacons::get_beacon`, and `app` turn/subscriber helpers; clean `git revert` restores baseline without schema impact.

## 16. Explicit Implementation Contract
- **Permitted Modifications (Stage B)**: `crates/engine/src/{client.rs, sse.rs, reasoning_parser.rs, lib.rs}`, `crates/agents/src/{dreadnought_model.rs, hook.rs, runner.rs, tools/{beacons,calendar,library,memory,tasks}.rs}`, `crates/beacons/src/engine.rs` (`get_beacon` only), `crates/verify/src/{pipeline.rs, helpers.rs, lib.rs}`, `crates/app/src/{subscribers.rs, verify_runner.rs, turn_runner.rs, agent_runner.rs}`, and tests in `crates/{engine,agents,verify,app}/tests/`.
- **Prohibited Modifications**: Do NOT modify `crates/ui/**`, `crates/storage/**`, `crates/core/**`, `crates/persona/**`, `crates/emotion/**`, `crates/heartbeat/**`, `crates/progress/**`, or SQLite migrations. Do NOT add fields to `AgentServices` or `VerifyTurnRequest`. Zero files `> 500` lines.
- **Preserved Interfaces**: Public signatures of `DreadnoughtClient`, `ChatRequest`, `ChatCompletion`, `StreamEvent`, `VerificationPipeline::{new, verify_turn}`, `AgentServices`, `VerifyTurnRequest`, `Beacons{Acknowledge,Snooze,Resolve,Create}Tool::new`, `AgentExecutionService`, `sanitize_args_json`, `to_rig_history`, and `default_allowed_tools` remain backward-compatible.
- **Tests That Must Pass**: `cargo test -p companion-engine -p companion-agents -p companion-verify -p companion`, plus `./scripts/verify.sh`.

## 17. Sign-Off Checklist
- [ ] `ISS-010`, `ISS-011`, `ISS-012`, `ISS-013` implemented within §16 Contract
- [ ] All 17 pre-fix reproduction tests and §14 acceptance tests pass
- [ ] Zero files > 500 lines; `#![deny(missing_docs)]` and `#![forbid(unsafe_code)]` intact
- [ ] `./scripts/verify.sh` 8/8 gates pass
