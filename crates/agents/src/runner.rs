//! Bounded multi-turn Rig agent definition and execution orchestrator.
//!
//! 1. Responsibility: Defines `AgentDefinition`, `AgentServices`, `AgentRunResult`, and `AgentExecutionService`.
//! 2. Why it exists: Enforces tool permissions, turn depth caps, wall-clock timeouts, and cancellation over Dreadnought.
//! 3. Architectural boundaries: Service orchestrator; connects `rig-agent`, `dreadnought_model`, `hook`, and `tools`.
//! 4. Dependencies: `rig-agent`, `rig-core`, `tokio`, `tokio-util`, `companion-{core,engine,memory,library,calendar,storage}`.
//! 5. Relationships: Invoked by `crates/app/src/agent_runner.rs` and Phase 5 integration tests.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use companion_beacons::BeaconService;
use companion_calendar::CalendarService;
use companion_core::{
    Beacon, MessageId, MessageRecord, MessageRole, MessageStatus, PersonaId, ToolExecutionRecord,
};
use companion_engine::{ChatPromptMessage, DreadnoughtClient};
use companion_library::LibraryService;
use companion_memory::EngramMemoryService;
use companion_storage::ToolRepository;
use rig_agent::AgentBuilder;
use rig_core::message::Message as RigMessage;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::dreadnought_model::build_dreadnought_model;
use crate::error::AgentError;
use crate::hook::TelemetryPermissionHook;
use crate::tools::beacons::{
    BeaconsAcknowledgeTool, BeaconsCreateTool, BeaconsListActiveTool, BeaconsResolveTool,
    BeaconsSnoozeTool,
};
use crate::tools::calendar::{CalendarCreateEventTool, CalendarListUpcomingTool, RoutineListTool};
use crate::tools::library::{
    LibraryIngestDeferredTool, LibraryListTool, LibrarySearchTool, LibraryStatusTool,
};
use crate::tools::memory::{MemoryRecallTool, MemoryStoreTool};
use crate::tools::tasks::{TaskCreateTool, TaskListTool, TaskSetStatusTool};

/// Canonical names of all built-in Phase 5 tools.
#[must_use]
pub fn default_allowed_tools() -> HashSet<String> {
    [
        "memory_recall",
        "memory_store",
        "library_list",
        "library_search",
        "library_status",
        "library_ingest_deferred",
        "calendar_list_upcoming",
        "calendar_create_event",
        "task_list",
        "task_create",
        "task_set_status",
        "routine_list",
        "beacons_list_active",
        "beacons_acknowledge",
        "beacons_snooze",
        "beacons_resolve",
        "beacons_create",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Configurable Rig agent profile and hard execution bounds.
#[derive(Debug, Clone)]
pub struct AgentDefinition {
    /// Human-readable agent name for telemetry and Rig logs.
    pub name: String,
    /// System preamble defining instructions and tool guidance.
    pub preamble: String,
    /// Whitelist of permitted tool names enforced by [`TelemetryPermissionHook`].
    pub allowed_tools: HashSet<String>,
    /// Optional explicit model ID override (auto-discovers from Dreadnought when `None`).
    pub model_override: Option<String>,
    /// Maximum tool-round depth per user prompt (`>= 1`).
    pub max_tool_depth: usize,
    /// Hard wall-clock deadline for the entire multi-turn run (`>= 1` seconds).
    pub max_duration_secs: u64,
    /// Optional sampling temperature override.
    pub temperature: Option<f64>,
}

impl Default for AgentDefinition {
    fn default() -> Self {
        let ag = companion_core::tuning::current_tuning().agents.clone();
        Self {
            name: "companion_assistant".to_owned(),
            preamble: "You are a helpful local assistant with verified tools for persona memory, personal library documents, calendar events, tasks, and routines. Call tools only when helpful, respect declined library files, and report errors accurately.".to_owned(),
            allowed_tools: default_allowed_tools(),
            model_override: None,
            max_tool_depth: (ag.max_tool_depth as usize).max(1),
            max_duration_secs: ag.max_duration_secs.max(5),
            temperature: Some(ag.temperature),
        }
    }
}

/// Runtime service handles bound into a single persona-scoped agent run.
#[derive(Clone)]
pub struct AgentServices {
    /// Active persona scope owning memory and library searches.
    pub persona_id: PersonaId,
    /// Persona-scoped Engram memory service.
    pub memory: EngramMemoryService,
    /// Personal knowledge library orchestrator.
    pub library: LibraryService,
    /// Calendar, task, and routine orchestrator.
    pub calendar: CalendarService,
    /// Attention Beacons orchestrator.
    pub beacons: BeaconService,
    /// SQLite repository persisting tool execution cards.
    pub tool_repo: ToolRepository,
    /// Optional live channel streaming [`ToolExecutionRecord`] updates to GPUI.
    pub updates_tx: Option<mpsc::Sender<ToolExecutionRecord>>,
}

/// Completed multi-turn Rig execution summary.
#[derive(Debug, Clone)]
pub struct AgentRunResult {
    /// Final natural-language assistant response emitted after tool turns settle.
    pub final_text: String,
    /// Effective Dreadnought model ID used for completions.
    pub model_id: String,
    /// Chronological list of executed or denied tool records.
    pub tool_executions: Vec<ToolExecutionRecord>,
    /// Toast-eligible Attention Beacons emitted via `beacons_create` during this run.
    pub toast_beacons: Vec<Beacon>,
}

/// Converts persisted [`MessageRecord`] history into chronological Rig messages.
#[must_use]
pub fn to_rig_history(messages: &[MessageRecord]) -> Vec<RigMessage> {
    messages
        .iter()
        .filter(|m| m.status == MessageStatus::Completed && !m.content.trim().is_empty())
        .filter_map(|m| match m.role {
            MessageRole::System => Some(RigMessage::system(m.content.clone())),
            MessageRole::User => Some(RigMessage::user(m.content.clone())),
            MessageRole::Assistant => Some(RigMessage::assistant(m.content.clone())),
            MessageRole::Tool => None,
        })
        .collect()
}

/// Converts budgeted, neutralized [`ChatPromptMessage`] history into chronological Rig messages.
#[must_use]
pub fn to_rig_history_from_prompt(messages: &[ChatPromptMessage]) -> Vec<RigMessage> {
    messages
        .iter()
        .filter(|m| !m.content.trim().is_empty())
        .filter_map(|m| match m.role.as_str() {
            "system" => Some(RigMessage::system(m.content.clone())),
            "user" => Some(RigMessage::user(m.content.clone())),
            "assistant" => Some(RigMessage::assistant(m.content.clone())),
            _ => None,
        })
        .collect()
}

/// Stateless orchestrator driving bounded Rig agent runs over Dreadnought.
pub struct AgentExecutionService;

impl AgentExecutionService {
    /// Executes a bounded multi-turn agent run for `user_prompt` anchored to `message_id`.
    pub async fn run_turn(
        client: &DreadnoughtClient,
        def: &AgentDefinition,
        services: &AgentServices,
        history: Vec<RigMessage>,
        user_prompt: &str,
        message_id: MessageId,
        cancel: CancellationToken,
    ) -> Result<AgentRunResult, AgentError> {
        if def.max_tool_depth == 0 {
            return Err(AgentError::InvalidConfig(
                "max_tool_depth must be >= 1".to_owned(),
            ));
        }
        if def.max_duration_secs == 0 {
            return Err(AgentError::InvalidConfig(
                "max_duration_secs must be >= 1".to_owned(),
            ));
        }
        if cancel.is_cancelled() {
            return Err(AgentError::Cancelled);
        }

        let (model, model_id) =
            build_dreadnought_model(client, def.model_override.as_deref(), cancel.clone()).await?;

        let hook = TelemetryPermissionHook::new(
            message_id,
            def.allowed_tools.clone(),
            def.max_tool_depth,
            services.tool_repo.clone(),
            services.updates_tx.clone(),
        );

        let toast_sink: Arc<Mutex<Vec<Beacon>>> = Arc::new(Mutex::new(Vec::new()));

        let agent = AgentBuilder::new(model)
            .name(&def.name)
            .preamble(&def.preamble)
            .default_max_turns(def.max_tool_depth.saturating_add(1))
            .tool(MemoryRecallTool::new(
                services.persona_id,
                services.memory.clone(),
            ))
            .tool(MemoryStoreTool::new(
                services.persona_id,
                services.memory.clone(),
            ))
            .tool(LibraryListTool::new(services.library.clone()))
            .tool(LibrarySearchTool::new(
                services.persona_id,
                services.library.clone(),
            ))
            .tool(LibraryStatusTool::new(services.library.clone()))
            .tool(LibraryIngestDeferredTool::new(
                services.persona_id,
                services.library.clone(),
            ))
            .tool(CalendarListUpcomingTool::new(services.calendar.clone()))
            .tool(CalendarCreateEventTool::new(services.calendar.clone()))
            .tool(TaskListTool::new(services.calendar.clone()))
            .tool(TaskCreateTool::new(services.calendar.clone()))
            .tool(TaskSetStatusTool::new(services.calendar.clone()))
            .tool(RoutineListTool::new(services.calendar.clone()))
            .tool(BeaconsListActiveTool::new(
                services.persona_id,
                services.beacons.clone(),
            ))
            .tool(BeaconsAcknowledgeTool::with_persona(
                services.persona_id,
                services.beacons.clone(),
            ))
            .tool(BeaconsSnoozeTool::with_persona(
                services.persona_id,
                services.beacons.clone(),
            ))
            .tool(BeaconsResolveTool::with_persona(
                services.persona_id,
                services.beacons.clone(),
            ))
            .tool(BeaconsCreateTool::with_toast_sink(
                services.persona_id,
                services.beacons.clone(),
                Arc::clone(&toast_sink),
            ))
            .add_hook(hook.clone())
            .build();

        let mut runner = agent
            .prompt(user_prompt)
            .max_turns(def.max_tool_depth.saturating_add(1));
        if !history.is_empty() {
            runner = runner.history(history);
        }
        if let Some(temp) = def.temperature {
            runner = runner.temperature(temp);
        }

        let deadline = Duration::from_secs(def.max_duration_secs);
        let run_result = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                hook.finalize_in_flight("cancelled by user").await;
                return Err(AgentError::Cancelled);
            }
            timed = tokio::time::timeout(deadline, runner.run()) => {
                match timed {
                    Ok(Ok(resp)) => resp,
                    Ok(Err(err)) => {
                        hook.finalize_in_flight(&err.to_string()).await;
                        return Err(AgentError::Prompt(Box::new(err)));
                    }
                    Err(_) => {
                        hook.finalize_in_flight(&format!("agent run timed out after {}s", def.max_duration_secs)).await;
                        return Err(AgentError::TimedOut(def.max_duration_secs));
                    }
                }
            }
        };

        let toast_beacons = toast_sink
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();

        Ok(AgentRunResult {
            final_text: run_result.output().to_owned(),
            model_id,
            tool_executions: hook.snapshot_records(),
            toast_beacons,
        })
    }
}
