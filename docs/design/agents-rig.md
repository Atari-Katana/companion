# Design Spec: `crates/agents` — `Rig` Agent Runtime & Visible Tool Execution

## 1. Responsibilities & Boundaries
- Integrates `rig-core =0.47.2` and `rig-agent =0.47.2` over the shared `crates/engine` Dreadnought transport (ADR-006).
- Provides configurable agent definitions, permission enforcement, argument validation, bounded multi-turn execution (max tool depth + max duration + cancellation), and live tool execution telemetry streamed into the GPUI chat timeline.

## 2. Agent Configuration & Execution Limits (`config.rs`, `runner.rs`)

```rust
pub struct AgentProfile {
    pub name: String,
    pub preamble: String,
    pub model_id: String,
    pub allowed_tools: HashSet<String>,
    pub max_tool_depth: usize,        // e.g. default 6
    pub max_run_duration: Duration,   // e.g. default 120s
    pub temperature: Option<f32>,
}
```

- Uses `rig_agent::AgentBuilder::new(dyn_model)` with `.preamble(...)` and registered `rig_core::tool::Tool` / `DynamicTool` implementations, executed via `AgentRunner` wrapped in `tokio::time::timeout(max_run_duration, ...)` and linked to the turn's `CancellationToken`.
- Uses `rig_agent::AgentHook` (`on_tool_call`, `on_tool_result`, `on_completion_call`) to:
  1. Enforce `allowed_tools` permission checks before execution (`ToolExecutionError::permission_denied` if unauthorized).
  2. Enforce `max_tool_depth` counter and reject runaway loops.
  3. Stream live `ToolUiEvent` updates (`Started { call_id, name, sanitized_args }`, `Completed { call_id, result_summary, duration_ms }`, `Failed { call_id, error, duration_ms }`) to `crates/ui` and persist `tool_executions` rows in SQLite.

## 3. Registered Tool Registry (`tools/`)

Every tool implements `rig_core::tool::Tool` with typed `Args` (`Deserialize + JsonSchema`), explicit validation, and non-swallowed typed errors:

| Category | Tool Name | Behavior & Safety Guard |
|---|---|---|
| Memory | `memory_recall` | Queries `crates/memory` strictly inside active `PersonaId` scope. |
| Memory | `memory_store` | Stores explicit user/agent fact inside active `PersonaId` scope. |
| Library | `library_list` | Lists `~/library` entries and statuses (`New`, `Deferred`, `Declined`, `Ingested`). |
| Library | `library_search` | Searches ingested library provenance facts. |
| Library | `library_ingest_deferred` | Ingests a `Deferred` file; **hard-fails** on `Declined` files. |
| Library | `library_status` | Returns metadata, chunk count, and status for a path. |
| Calendar | `calendar_list` / `calendar_create` / `calendar_update` / `calendar_delete` | CRUD over events + RRULE validation. |
| Tasks | `task_list` / `task_create` / `task_complete` / `task_delete` | CRUD + bidirectional Event sync. |
| Routines | `routine_list` / `routine_create` / `routine_toggle` | Manage recurring templates. |
| Signals | `signals_list_active` | Lists active/snoozed signals for `Global | ActivePersona`. |
| Signals | `signals_acknowledge` | Transitions `Active -> Acknowledged` with audit note. |
| Signals | `signals_snooze` | Transitions `Active -> Snoozed(until)` (bounded duration). |
| Signals | `signals_resolve` | Transitions to `Resolved` with resolution note. |
| Signals | `signals_create` | Creates `Custom` signal; strictly rate-limited (e.g. max 3/min) and permission-checked. |

## 4. Argument Sanitization & Error Transparency
- Sensitive keys or oversized payloads are truncated/redacted before rendering in UI tool cards (`sanitized_args`), while full tool errors are surfaced visibly in red error badges on the chat card—never converted to `Ok` or fabricated outputs.
