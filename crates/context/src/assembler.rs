//! Priority-based, token-budgeted conversational prompt assembler.
//!
//! 1. Responsibility: Combines system prompt, emotion, operational beacons/schedule, Engram memory, and rolling turns.
//! 2. Why it exists: Enforces model context limits cleanly while preserving latest turns and critical alerts.
//! 3. Architectural boundaries: Pure deterministic prompt builder; zero I/O or database queries.
//! 4. Dependencies: `dreadnought-{core,engine,memory}`, `jamjet-engram`.
//! 5. Relationships: Called in `crates/app/src/turn_runner.rs` and `crates/verify` before calling Dreadnought.

use dreadnought_core::MessageRecord;
use dreadnought_engine::ChatPromptMessage;
use dreadnought_memory::EngramMemoryService;
use engram::{CharTokenEstimator, Fact, TokenEstimator};

/// Budget parameters controlling [`ContextAssembler`] packing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextBudgetConfig {
    /// Total model context window in tokens (e.g. `8192`).
    pub max_context_tokens: usize,
    /// Reserved headroom for completion tokens (e.g. `1024`).
    pub completion_reserve_tokens: usize,
    /// Percentage cap (0..=100) for Priority 2 operational blocks.
    pub operational_pct: usize,
    /// Percentage cap (0..=100) for Priority 3 recalled memory & library context.
    pub memory_pct: usize,
}

impl Default for ContextBudgetConfig {
    fn default() -> Self {
        Self {
            max_context_tokens: 8192,
            completion_reserve_tokens: 1024,
            operational_pct: 12,
            memory_pct: 25,
        }
    }
}

/// Inputs supplied to [`ContextAssembler::assemble`].
pub struct ContextInputs<'a> {
    /// Active persona base system prompt.
    pub persona_system_prompt: &'a str,
    /// Natural-language affective prose from `crates/emotion`.
    pub emotion_prose: &'a str,
    /// Formatted `[ACTIVE ATTENTION BEACONS]` block (empty if none active).
    pub operational_beacons: &'a str,
    /// Formatted `[UPCOMING SCHEDULE]` block (empty if none upcoming).
    pub operational_schedule: &'a str,
    /// Recalled Engram memories + ingested Library chunks.
    pub recalled_facts: &'a [Fact],
    /// Historical messages in chronological order (oldest first).
    pub history: &'a [MessageRecord],
}

/// Assembled chat prompt messages paired with token telemetry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssembledPrompt {
    /// Ordered messages ready for `ChatRequest::new`.
    pub messages: Vec<ChatPromptMessage>,
    /// Approximate total prompt tokens packed.
    pub estimated_tokens: usize,
    /// Number of recalled history turns retained after newest-first budget packing.
    pub retained_history_turns: usize,
}

/// Deterministic prompt assembler enforcing hard token budgets.
#[derive(Debug, Clone, Default)]
pub struct ContextAssembler {
    config: ContextBudgetConfig,
}

impl ContextAssembler {
    /// Creates a new assembler with custom [`ContextBudgetConfig`].
    #[must_use]
    pub const fn new(config: ContextBudgetConfig) -> Self {
        Self { config }
    }

    /// Assembles a budgeted prompt prioritizing identity/emotion -> operational -> memory -> newest history.
    #[must_use]
    pub fn assemble(
        &self,
        inputs: &ContextInputs<'_>,
        memory: &EngramMemoryService,
    ) -> AssembledPrompt {
        let est = CharTokenEstimator;
        let total_budget = self
            .config
            .max_context_tokens
            .saturating_sub(self.config.completion_reserve_tokens)
            .max(512);

        // Priority 1: Persona system prompt + natural-language emotion state.
        let mut system_sections = Vec::new();
        if !inputs.persona_system_prompt.trim().is_empty() {
            system_sections.push(inputs.persona_system_prompt.trim().to_owned());
        }
        if !inputs.emotion_prose.trim().is_empty() {
            system_sections.push(inputs.emotion_prose.trim().to_owned());
        }

        // Priority 2: Always-injected operational context (beacons + schedule), capped cleanly.
        let op_budget = (total_budget * self.config.operational_pct) / 100;
        let mut op_block = String::new();
        for piece in [inputs.operational_beacons, inputs.operational_schedule] {
            let t = piece.trim();
            if t.is_empty() {
                continue;
            }
            let cand = if op_block.is_empty() {
                t.to_owned()
            } else {
                format!("{op_block}\n\n{t}")
            };
            if est.estimate(&cand) <= op_budget {
                op_block = cand;
            }
        }
        if !op_block.is_empty() {
            system_sections.push(op_block);
        }

        // Priority 3: Budgeted Engram & Library facts.
        let mem_budget = (total_budget * self.config.memory_pct) / 100;
        let mem_block = memory.format_recalled_context(inputs.recalled_facts, mem_budget);
        if !mem_block.is_empty() {
            system_sections.push(mem_block);
        }

        let sys_content = system_sections.join("\n\n");
        let sys_tokens = est.estimate(&sys_content) + 4;
        let mut remaining_history_budget = total_budget.saturating_sub(sys_tokens);

        // Priority 4: Pack rolling history newest-first so latest user turn & replies are never dropped.
        let mut packed_rev = Vec::new();
        for msg in inputs.history.iter().rev() {
            if msg.content.trim().is_empty() {
                continue;
            }
            let cost = est.estimate(&msg.content) + 4;
            if cost > remaining_history_budget && !packed_rev.is_empty() {
                break;
            }
            remaining_history_budget = remaining_history_budget.saturating_sub(cost);
            packed_rev.push(ChatPromptMessage {
                role: msg.role.as_str().to_owned(),
                content: msg.content.clone(),
            });
        }
        packed_rev.reverse();

        let retained_history_turns = packed_rev.len();
        let history_tokens: usize = packed_rev
            .iter()
            .map(|m| est.estimate(&m.content) + 4)
            .sum();

        let mut messages = Vec::with_capacity(1 + packed_rev.len());
        messages.push(ChatPromptMessage {
            role: "system".to_owned(),
            content: sys_content,
        });
        messages.extend(packed_rev);

        AssembledPrompt {
            messages,
            estimated_tokens: sys_tokens + history_tokens,
            retained_history_turns,
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use dreadnought_core::{
        ConversationId, EventBus, MessageId, MessageRecord, MessageRole, MessageStatus, PersonaId,
    };
    use dreadnought_memory::EngramMemoryService;
    use dreadnought_storage::Database;

    use super::{ContextAssembler, ContextBudgetConfig, ContextInputs};

    #[test]
    fn budget_assembly_keeps_latest_turns_when_history_overflows() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let mem = rt.block_on(async {
            let db = Database::open_in_memory().await.expect("db");
            EngramMemoryService::open(&db, EventBus::new(16))
                .await
                .expect("mem")
        });

        let cid = ConversationId::new();
        let pid = PersonaId::new();
        let old_msg = MessageRecord {
            id: MessageId::new(),
            conversation_id: cid,
            persona_id: pid,
            role: MessageRole::User,
            content: "OLD_TURN_SHOULD_DROP ".repeat(400),
            reasoning_content: None,
            status: MessageStatus::Completed,
            token_count: None,
            created_at: Utc::now(),
        };
        let new_msg = MessageRecord {
            id: MessageId::new(),
            conversation_id: cid,
            persona_id: pid,
            role: MessageRole::User,
            content: "LATEST_TURN_MUST_STAY".to_owned(),
            reasoning_content: None,
            status: MessageStatus::Completed,
            token_count: None,
            created_at: Utc::now(),
        };

        let asm = ContextAssembler::new(ContextBudgetConfig {
            max_context_tokens: 1500,
            completion_reserve_tokens: 500,
            ..Default::default()
        });
        let history = [old_msg, new_msg];
        let assembled = asm.assemble(
            &ContextInputs {
                persona_system_prompt: "You are helpful.",
                emotion_prose: "You feel calm.",
                operational_beacons: "[ACTIVE ATTENTION BEACONS]\n- Deadline soon",
                operational_schedule: "",
                recalled_facts: &[],
                history: &history,
            },
            &mem,
        );

        assert_eq!(assembled.retained_history_turns, 1);
        assert_eq!(assembled.messages[1].content, "LATEST_TURN_MUST_STAY");
        assert!(
            assembled.messages[0]
                .content
                .contains("ACTIVE ATTENTION BEACONS")
        );
    }
}
