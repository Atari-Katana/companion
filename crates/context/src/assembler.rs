//! Priority-based, token-budgeted conversational prompt assembler.
//!
//! 1. Responsibility: Combines system prompt, emotion, operational signals/schedule, Engram memory, and rolling turns.
//! 2. Why it exists: Enforces model context limits cleanly while preserving latest turns and critical alerts.
//! 3. Architectural boundaries: Pure deterministic prompt builder; zero I/O or database queries.
//! 4. Dependencies: `companion-{core,engine,memory}`, `jamjet-engram`.
//! 5. Relationships: Called in `crates/app/src/turn_runner.rs` and `crates/verify` before calling Dreadnought.

use companion_core::{MessageRecord, MessageRole, MessageStatus};
use companion_engine::ChatPromptMessage;
use companion_memory::{EngramMemoryService, RecallBundle};
use engram::{CharTokenEstimator, Fact, TokenEstimator};

use crate::evidence_format::{
    EPISTEMIC_GROUNDING_INSTRUCTIONS, format_evidence_bundle, format_recalled_facts_with_epistemic,
    inject_evicted_excerpt_in_budget,
};
use crate::history::{
    HistoryPolicy, drop_orphaned_leading_assistants, filter_history_records, fit_to_token_budget,
    neutralize_control_tokens, to_wire_history_message,
};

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
    /// Formatted `[ACTIVE SIGNALS]` block (empty if none active).
    pub operational_signals: &'a str,
    /// Formatted `[UPCOMING SCHEDULE]` block (empty if none upcoming).
    pub operational_schedule: &'a str,
    /// Recalled Engram memories + ingested Library chunks.
    pub recalled_facts: &'a [Fact],
    /// Optional stratified MGI retrieval bundle carrying provenance, history, and conflicts.
    pub evidence_bundle: Option<&'a RecallBundle>,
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

    /// Returns a copy of the active [`ContextBudgetConfig`].
    #[must_use]
    pub const fn config(&self) -> ContextBudgetConfig {
        self.config
    }

    /// Returns a cloned assembler with `max_context_tokens` clamped to `512..=131_072`.
    #[must_use]
    pub fn with_max_context_tokens(&self, max_context_tokens: usize) -> Self {
        let clamped = max_context_tokens.clamp(512, 131_072);
        let div = (companion_core::tuning::current_tuning()
            .context
            .small_window_reserve_divisor as usize)
            .clamp(2, 8);
        let completion_reserve_tokens = if clamped <= 2048 {
            (clamped / div)
                .min(self.config.completion_reserve_tokens)
                .max(128)
        } else {
            self.config.completion_reserve_tokens.min(clamped / 2)
        };
        Self {
            config: ContextBudgetConfig {
                max_context_tokens: clamped,
                completion_reserve_tokens,
                ..self.config
            },
        }
    }

    /// Assembles a budgeted prompt prioritizing identity/emotion -> operational -> memory -> newest history.
    #[must_use]
    pub fn assemble(
        &self,
        inputs: &ContextInputs<'_>,
        memory: &EngramMemoryService,
    ) -> AssembledPrompt {
        self.assemble_with_estimator(inputs, memory, &CharTokenEstimator)
    }

    /// Assembles a budgeted prompt using a caller-supplied [`TokenEstimator`].
    #[must_use]
    pub fn assemble_with_estimator(
        &self,
        inputs: &ContextInputs<'_>,
        memory: &EngramMemoryService,
        est: &dyn TokenEstimator,
    ) -> AssembledPrompt {
        let total_budget = self
            .config
            .max_context_tokens
            .saturating_sub(self.config.completion_reserve_tokens);
        if total_budget <= 4 {
            return AssembledPrompt {
                messages: Vec::new(),
                estimated_tokens: 0,
                retained_history_turns: 0,
            };
        }

        let policy = HistoryPolicy::default();
        let filtered_history = filter_history_records(inputs.history, policy);
        let latest_user_reserve =
            reserve_latest_user_budget(&filtered_history, total_budget, policy, est);
        let sys_text_budget = total_budget
            .saturating_sub(4)
            .saturating_sub(latest_user_reserve);
        let mut sys_content = String::new();

        // Precompute Priority 2 & Priority 3 blocks + reserves so rich personas never starve them.
        let has_memory = !inputs.recalled_facts.is_empty()
            || inputs.evidence_bundle.is_some_and(|b| {
                !b.current.is_empty() || !b.historical.is_empty() || !b.open_conflicts.is_empty()
            });
        let grounding_rule = if !inputs.persona_system_prompt.trim().is_empty()
            && (total_budget >= 512 || has_memory)
        {
            EPISTEMIC_GROUNDING_INSTRUCTIONS
        } else {
            ""
        };
        let op_cap = (total_budget * self.config.operational_pct) / 100;
        let op_block = build_operational_block(inputs, op_cap, est);
        let op_res = if op_block.is_empty() {
            0
        } else {
            est.estimate(&op_block) + 4
        };
        let mem_cap = (total_budget * self.config.memory_pct) / 100;
        let mem_block = build_memory_block(inputs, memory, mem_cap, est);
        let mem_res = if mem_block.trim().is_empty() {
            0
        } else {
            est.estimate(&mem_block) + 4
        };
        let emo_trimmed = neutralize_control_tokens(inputs.emotion_prose.trim());
        let emo_res = if emo_trimmed.is_empty() {
            0
        } else {
            (est.estimate(emo_trimmed.as_ref()) + 4).min(sys_text_budget / 5)
        };
        let ground_res = if grounding_rule.is_empty() {
            0
        } else {
            (est.estimate(grounding_rule) + 4).min(sys_text_budget / 3)
        };
        let hist_res = estimate_prior_history_reserve(&filtered_history, total_budget, policy, est);

        // Priority 1: Persona system prompt (bounded when secondary sections need headroom), emotion, grounding.
        let persona_trimmed = neutralize_control_tokens(inputs.persona_system_prompt.trim());
        let persona_floor = est
            .estimate(persona_trimmed.as_ref())
            .min(sys_text_budget / 5);
        let other_reserves = emo_res + ground_res + op_res + mem_res + hist_res;
        let persona_budget = sys_text_budget
            .saturating_sub(other_reserves)
            .max(persona_floor)
            .min(sys_text_budget);
        for (piece_cap, trimmed) in [
            (persona_budget, persona_trimmed.as_ref()),
            (emo_res.saturating_sub(2), emo_trimmed.as_ref()),
            (ground_res.saturating_sub(2), grounding_rule.trim()),
        ] {
            if trimmed.is_empty() {
                continue;
            }
            let sep_len = if sys_content.is_empty() { 0 } else { 2 };
            let used = est.estimate(&sys_content);
            if used + sep_len >= sys_text_budget {
                break;
            }
            let avail = (sys_text_budget - used - sep_len).min(piece_cap);
            let fitted = fit_to_token_budget(est, trimmed, avail);
            if !fitted.is_empty() {
                if !sys_content.is_empty() {
                    sys_content.push_str("\n\n");
                }
                sys_content.push_str(&fitted);
            }
        }

        // Priority 2 & Priority 3: Append bounded operational and recalled memory/library sections.
        append_system_section(est, &mut sys_content, &op_block, sys_text_budget);
        append_system_section(est, &mut sys_content, &mem_block, sys_text_budget);
        if mem_block.trim().is_empty() && sys_content.contains("reflective of shared past context")
        {
            sys_content = sys_content.replace(
                "reflective of shared past context",
                "balanced and situational",
            );
        }

        let mut sys_tokens = if sys_content.is_empty() {
            0
        } else {
            est.estimate(&sys_content) + 4
        };
        let mut remaining_history_budget = total_budget.saturating_sub(sys_tokens);

        // Priority 4: Pack completed non-aborted rolling history newest-first within remaining budget.
        let mut packed_rev = Vec::new();
        let mut evicted_users = Vec::new();
        let mut history_tokens = 0_usize;
        let mut budget_exhausted = false;
        for msg in filtered_history.iter().copied().rev() {
            if budget_exhausted {
                if msg.role == MessageRole::User {
                    evicted_users.push(msg);
                }
                continue;
            }
            let Some(wire_msg) = to_wire_history_message(msg, policy) else {
                continue;
            };
            let cost = est.estimate(&wire_msg.content) + 4;
            if cost <= remaining_history_budget {
                remaining_history_budget = remaining_history_budget.saturating_sub(cost);
                history_tokens += cost;
                packed_rev.push(wire_msg);
            } else if packed_rev.is_empty() && remaining_history_budget > 4 {
                let text_cap = remaining_history_budget - 4;
                let truncated = fit_to_token_budget(est, wire_msg.content.trim(), text_cap);
                if !truncated.is_empty() {
                    history_tokens += est.estimate(&truncated) + 4;
                    packed_rev.push(ChatPromptMessage {
                        role: wire_msg.role,
                        content: truncated,
                    });
                }
                budget_exhausted = true;
            } else {
                if msg.role == MessageRole::User {
                    evicted_users.push(msg);
                }
                budget_exhausted = true;
            }
        }
        if !evicted_users.is_empty() {
            let latest_q = filtered_history
                .iter()
                .rev()
                .find(|m| m.role == MessageRole::User)
                .map_or("", |m| m.content.as_str());
            inject_evicted_excerpt_in_budget(
                est,
                total_budget,
                &mut sys_content,
                &mut sys_tokens,
                &mut packed_rev,
                &mut history_tokens,
                &evicted_users,
                latest_q,
                policy.drop_orphaned_leading_assistant,
            );
        }
        packed_rev.reverse();
        if policy.drop_orphaned_leading_assistant {
            let pre_drop_len = packed_rev.len();
            drop_orphaned_leading_assistants(&mut packed_rev);
            if packed_rev.len() != pre_drop_len {
                history_tokens = packed_rev
                    .iter()
                    .map(|m| est.estimate(&m.content) + 4)
                    .sum();
            }
        }

        let retained_history_turns = packed_rev.len();

        let mut messages =
            Vec::with_capacity(usize::from(!sys_content.is_empty()) + packed_rev.len());
        if !sys_content.is_empty() {
            messages.push(ChatPromptMessage {
                role: "system".to_owned(),
                content: sys_content,
            });
        }
        messages.extend(packed_rev);

        AssembledPrompt {
            messages,
            estimated_tokens: sys_tokens + history_tokens,
            retained_history_turns,
        }
    }
}

fn reserve_latest_user_budget(
    history: &[&MessageRecord],
    total_budget: usize,
    policy: HistoryPolicy,
    est: &dyn TokenEstimator,
) -> usize {
    if total_budget < 10 {
        return 0;
    }
    let Some(latest_user) = history
        .iter()
        .copied()
        .rev()
        .find(|m| m.role == MessageRole::User && m.status == MessageStatus::Completed)
    else {
        return 0;
    };
    let Some(wire) = to_wire_history_message(latest_user, policy) else {
        return 0;
    };
    let wire_cost = est.estimate(&wire.content) + 4;
    let floor = (total_budget / 2).max(1);
    wire_cost.min(floor).min(total_budget.saturating_sub(4))
}

fn append_system_section(
    est: &dyn TokenEstimator,
    sys_content: &mut String,
    section: &str,
    sys_text_budget: usize,
) {
    if section.is_empty() {
        return;
    }
    if sys_content.is_empty() {
        if est.estimate(section) <= sys_text_budget {
            sys_content.push_str(section);
        }
        return;
    }
    let prev_len = sys_content.len();
    sys_content.reserve(2 + section.len());
    sys_content.push_str("\n\n");
    sys_content.push_str(section);
    if est.estimate(sys_content) > sys_text_budget {
        sys_content.truncate(prev_len);
    }
}

fn build_operational_block(
    inputs: &ContextInputs<'_>,
    op_budget: usize,
    est: &dyn TokenEstimator,
) -> String {
    let mut op_block = String::new();
    if op_budget < 4 {
        return op_block;
    }
    for piece in [inputs.operational_signals, inputs.operational_schedule] {
        let t = neutralize_control_tokens(piece.trim());
        let t = t.as_ref();
        if t.is_empty() {
            continue;
        }
        if op_block.is_empty() {
            if est.estimate(t) <= op_budget {
                op_block.push_str(t);
            } else {
                op_block = fit_to_token_budget(est, t, op_budget);
            }
        } else {
            append_system_section(est, &mut op_block, t, op_budget);
        }
    }
    op_block
}

fn build_memory_block(
    inputs: &ContextInputs<'_>,
    memory: &EngramMemoryService,
    mem_budget: usize,
    est: &dyn TokenEstimator,
) -> String {
    if mem_budget == 0 {
        return String::new();
    }
    let raw = if let Some(bundle) = inputs.evidence_bundle {
        format_evidence_bundle(bundle, mem_budget, est)
    } else if !inputs.recalled_facts.is_empty() {
        let formatted =
            format_recalled_facts_with_epistemic(inputs.recalled_facts, mem_budget, est);
        if formatted.is_empty() {
            memory.format_recalled_context(inputs.recalled_facts, mem_budget)
        } else {
            formatted
        }
    } else {
        String::new()
    };
    let neutralized = neutralize_control_tokens(&raw);
    if est.estimate(neutralized.as_ref()) <= mem_budget {
        neutralized.into_owned()
    } else {
        fit_to_token_budget(est, neutralized.as_ref(), mem_budget)
    }
}

fn estimate_prior_history_reserve(
    history: &[&MessageRecord],
    total_budget: usize,
    policy: HistoryPolicy,
    est: &dyn TokenEstimator,
) -> usize {
    if history.len() <= 1 || total_budget < 32 {
        return 0;
    }
    let prior_sum: usize = history[..history.len() - 1]
        .iter()
        .filter_map(|m| to_wire_history_message(m, policy))
        .map(|w| est.estimate(&w.content) + 4)
        .sum();
    prior_sum.min(total_budget / 3)
}

#[cfg(test)]
#[path = "assembler_tests.rs"]
mod tests;
