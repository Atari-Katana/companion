//! Rig tools for persona-scoped Engram memory recall and fact storage.
//!
//! 1. Responsibility: Exposes `memory_recall` and `memory_store` strictly bound to the active `PersonaId`.
//! 2. Why it exists: Allows agents to query and store memories without ever crossing persona isolation boundaries.
//! 3. Architectural boundaries: Service tool adapter over `EngramMemoryService`.
//! 4. Dependencies: `rig-core`, `schemars`, `serde`, `companion-{core,memory}`, `jamjet-engram`.
//! 5. Relationships: Registered by `crates/agents/src/runner.rs`.

use companion_core::PersonaId;
use companion_memory::{EngramMemoryService, MemoryServiceError};
use engram::MemoryTier;
use rig_core::tool::{Tool, ToolContext, ToolExecutionError, args_schema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn map_memory_error(err: MemoryServiceError) -> ToolExecutionError {
    ToolExecutionError::other(err.to_string())
}

/// Arguments for `memory_recall`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct MemoryRecallArgs {
    /// Natural language query to recall facts for the active persona.
    pub query: String,
    /// Maximum number of recalled facts (clamped between 1 and 20).
    #[serde(default = "default_recall_limit")]
    pub max_results: usize,
}

const fn default_recall_limit() -> usize {
    6
}

/// Returned recalled memory entry.
#[derive(Debug, Serialize)]
pub struct RecalledFactItem {
    /// Stored fact statement.
    pub text: String,
    /// Engram memory tier (`working`, `conversation`, `knowledge`).
    pub tier: String,
    /// Optional provenance source.
    pub source: Option<String>,
    /// Optional fact category.
    pub category: Option<String>,
}

/// Rig tool querying [`EngramMemoryService`] inside a single `PersonaId` scope.
#[derive(Clone)]
pub struct MemoryRecallTool {
    persona_id: PersonaId,
    memory: EngramMemoryService,
}

impl MemoryRecallTool {
    /// Creates a new persona-scoped memory recall tool.
    #[must_use]
    pub const fn new(persona_id: PersonaId, memory: EngramMemoryService) -> Self {
        Self { persona_id, memory }
    }
}

impl Tool for MemoryRecallTool {
    const NAME: &'static str = "memory_recall";
    type Args = MemoryRecallArgs;
    type Output = Vec<RecalledFactItem>;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Recall relevant semantic or episodic facts strictly from the active persona's memory."
            .to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let trimmed = args.query.trim();
        if trimmed.is_empty() {
            return Err(ToolExecutionError::invalid_args("query must not be empty"));
        }
        let limit = args.max_results.clamp(1, 20);
        let facts = self
            .memory
            .recall_for_turn(self.persona_id, trimmed, limit)
            .await
            .map_err(map_memory_error)?;

        Ok(facts
            .into_iter()
            .map(|f| RecalledFactItem {
                text: f.text,
                tier: match f.tier {
                    MemoryTier::Working => "working",
                    MemoryTier::Conversation => "conversation",
                    MemoryTier::Knowledge => "knowledge",
                }
                .to_owned(),
                source: f.source,
                category: f.category,
            })
            .collect())
    }
}

/// Arguments for `memory_store`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct MemoryStoreArgs {
    /// Concise factual statement to persist into the active persona's Engram memory.
    pub text: String,
    /// Memory tier: `working`, `conversation`, or `knowledge` (default: `knowledge`).
    #[serde(default)]
    pub tier: Option<String>,
    /// Optional semantic category label.
    #[serde(default)]
    pub category: Option<String>,
}

/// Confirmation returned after storing a memory fact.
#[derive(Debug, Serialize)]
pub struct StoredFactOutput {
    /// Persisted Engram fact UUID.
    pub fact_id: String,
    /// Memory tier stored into.
    pub tier: String,
}

/// Rig tool storing durable facts into [`EngramMemoryService`] inside a single `PersonaId` scope.
#[derive(Clone)]
pub struct MemoryStoreTool {
    persona_id: PersonaId,
    memory: EngramMemoryService,
}

impl MemoryStoreTool {
    /// Creates a new persona-scoped memory storage tool.
    #[must_use]
    pub const fn new(persona_id: PersonaId, memory: EngramMemoryService) -> Self {
        Self { persona_id, memory }
    }
}

impl Tool for MemoryStoreTool {
    const NAME: &'static str = "memory_store";
    type Args = MemoryStoreArgs;
    type Output = StoredFactOutput;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Store a durable fact, user preference, or episodic note in the active persona's memory."
            .to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let text = args.text.trim();
        if text.is_empty() {
            return Err(ToolExecutionError::invalid_args("text must not be empty"));
        }
        let tier = match args.tier.as_deref() {
            None => MemoryTier::Knowledge,
            Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "knowledge" => MemoryTier::Knowledge,
                "working" => MemoryTier::Working,
                "conversation" => MemoryTier::Conversation,
                _ => {
                    return Err(ToolExecutionError::invalid_args(format!(
                        "unsupported tier `{raw}`; expected working, conversation, or knowledge"
                    )));
                }
            },
        };
        let category = args
            .category
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let id = self
            .memory
            .store_fact(
                self.persona_id,
                text,
                tier.clone(),
                category,
                Some("agent_tool:memory_store"),
            )
            .await
            .map_err(map_memory_error)?;

        Ok(StoredFactOutput {
            fact_id: id.to_string(),
            tier: match tier {
                MemoryTier::Working => "working",
                MemoryTier::Conversation => "conversation",
                MemoryTier::Knowledge => "knowledge",
            }
            .to_owned(),
        })
    }
}
