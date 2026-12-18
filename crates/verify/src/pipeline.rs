//! Seven-step Chain of Verification execution pipeline.
//!
//! 1. Responsibility: Runs Drafting -> Question Planning -> Blind Evidence QA -> Cross-Check -> Revision.
//! 2. Why it exists: Ensures independent verification without confirmation bias from the initial draft.
//! 3. Architectural boundaries: Service orchestration over `DreadnoughtClient` and `EngramMemoryService`.
//! 4. Dependencies: `companion-{core,engine,memory}`, `serde`, `serde_json`, `tokio`, `tokio-util`.
//! 5. Relationships: Invoked by `crates/app` when per-turn verification is enabled.

use chrono::Utc;
use companion_core::{
    ClaimVerificationResult, DomainEvent, EventBus, MessageId, MessageRecord, PersonaId,
    VerificationDiscrepancy, VerificationQa, VerificationReport, VerificationStatus, VerifyConfig,
    VerifyStage,
};
use companion_engine::{
    ChatPromptMessage, ChatRequest, DreadnoughtClient, default_chat_stop_sequences,
};
use companion_memory::{EngramMemoryService, query_asks_for_history};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::VerifyError;
use crate::helpers::{
    build_blind_evidence, build_revise_messages, parse_cross_check_json, parse_questions_json,
};
use crate::memory_grounding::{apply_memory_grounding_checks, bundle_to_evidence_pairs};

/// Inputs required to verify an assistant turn.
pub struct VerifyTurnRequest {
    /// Owning persona scope for independent evidence lookup.
    pub persona_id: PersonaId,
    /// Assistant placeholder message ID being verified.
    pub message_id: MessageId,
    /// Selected Dreadnought model identifier.
    pub model_id: Option<String>,
    /// Assembled conversational prompt messages (system + rolling history + user turn).
    pub prompt_messages: Vec<ChatPromptMessage>,
    /// Recent conversation history used as supplementary evidence during Step 3.
    pub recent_history: Vec<MessageRecord>,
    /// Optional operational schedule/signal snippet for grounded app-state evidence.
    pub app_data_evidence: String,
}

/// Verified final output and structured provenance report emitted at Step 7.
#[derive(Debug, Clone)]
pub struct VerificationOutcome {
    /// Verified final response text safe to display to the user.
    pub final_content: String,
    /// Structured provenance report for SQLite persistence and the GPUI panel.
    pub report: VerificationReport,
}

/// Stateless 7-step Chain of Verification runner bounded by [`VerifyConfig`].
#[derive(Clone)]
pub struct VerificationPipeline {
    config: VerifyConfig,
    client: DreadnoughtClient,
    memory: EngramMemoryService,
    event_bus: EventBus,
}

impl VerificationPipeline {
    /// Creates a new [`VerificationPipeline`].
    #[must_use]
    pub const fn new(
        config: VerifyConfig,
        client: DreadnoughtClient,
        memory: EngramMemoryService,
        event_bus: EventBus,
    ) -> Self {
        Self {
            config,
            client,
            memory,
            event_bus,
        }
    }

    /// Executes Steps 1–7, emitting stage notifications and never returning an unverified draft on error.
    pub async fn verify_turn(
        &self,
        req: VerifyTurnRequest,
        stage_tx: Option<mpsc::Sender<VerifyStage>>,
        cancel: CancellationToken,
    ) -> Result<VerificationOutcome, VerifyError> {
        check_cancel(&cancel)?;
        emit_stage(&stage_tx, VerifyStage::Drafting, &cancel).await;
        let draft = self
            .complete_step(
                "step1_draft",
                req.model_id.clone(),
                req.prompt_messages.clone(),
                false,
                &cancel,
            )
            .await?;

        self.verify_steps_2_to_7(req, draft, stage_tx, cancel).await
    }

    /// Verifies an externally produced non-empty `draft` (e.g., after tool execution) through Steps 2–7.
    pub async fn verify_draft(
        &self,
        req: VerifyTurnRequest,
        draft: String,
        stage_tx: Option<mpsc::Sender<VerifyStage>>,
        cancel: CancellationToken,
    ) -> Result<VerificationOutcome, VerifyError> {
        check_cancel(&cancel)?;
        if draft.trim().is_empty() {
            return Err(VerifyError::EngineStep {
                step: "step1_draft",
                details: "draft output was empty and cannot be verified".to_owned(),
            });
        }
        self.verify_steps_2_to_7(req, draft, stage_tx, cancel).await
    }

    async fn verify_steps_2_to_7(
        &self,
        req: VerifyTurnRequest,
        draft: String,
        stage_tx: Option<mpsc::Sender<VerifyStage>>,
        cancel: CancellationToken,
    ) -> Result<VerificationOutcome, VerifyError> {
        // Step 2: Verification question planning.
        check_cancel(&cancel)?;
        emit_stage(&stage_tx, VerifyStage::PlanningQuestions, &cancel).await;
        let questions = self
            .plan_questions(req.model_id.clone(), &draft, &cancel)
            .await?;

        // Step 3: Independent evidence gathering & blind answering (NO draft passed here!).
        let total = questions.len();
        let mut qa_items = Vec::with_capacity(total);
        for (idx, q) in questions.into_iter().enumerate() {
            check_cancel(&cancel)?;
            emit_stage(
                &stage_tx,
                VerifyStage::GatheringEvidence {
                    question_idx: idx + 1,
                    total,
                },
                &cancel,
            )
            .await;
            let qa = self.answer_question_blindly(&req, &q, &cancel).await?;
            qa_items.push(qa);
        }

        // Steps 4 & 5: Cross-check draft claims against independent answers and flag discrepancies.
        check_cancel(&cancel)?;
        emit_stage(&stage_tx, VerifyStage::CrossChecking, &cancel).await;
        let user_text = req
            .prompt_messages
            .iter()
            .rfind(|m| m.role == "user")
            .map_or("", |m| m.content.as_str());
        let (mut discrepancies, claim_verdicts): (
            Vec<VerificationDiscrepancy>,
            Vec<ClaimVerificationResult>,
        ) = if qa_items.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            let mut discs = self
                .cross_check(req.model_id.clone(), &draft, &qa_items, &cancel)
                .await?;
            let verdicts = apply_memory_grounding_checks(user_text, &draft, &qa_items, &mut discs);
            (discs, verdicts)
        };
        let _ = &mut discrepancies;

        // Step 6: Revise draft if unsupported claims or contradictions were flagged.
        check_cancel(&cancel)?;
        let (final_content, was_revised) = if discrepancies.is_empty() {
            (draft, false)
        } else {
            emit_stage(&stage_tx, VerifyStage::Revising, &cancel).await;
            let revised = self
                .revise_draft(
                    req.model_id.clone(),
                    &req.prompt_messages,
                    &draft,
                    &qa_items,
                    &discrepancies,
                    &cancel,
                )
                .await?;
            (revised, true)
        };

        // Step 7: Package provenance report and emit completion event.
        check_cancel(&cancel)?;
        emit_stage(&stage_tx, VerifyStage::Completed, &cancel).await;
        let discrepancy_count = discrepancies.len();
        companion_core::tuning::global_telemetry().record_verify(discrepancy_count);
        let report = VerificationReport {
            message_id: req.message_id,
            qa_items,
            discrepancies,
            was_revised,
            status: if total == 0 {
                VerificationStatus::SkippedNoClaims
            } else {
                VerificationStatus::Completed
            },
            claim_verdicts,
            created_at: Utc::now(),
        };
        self.event_bus.publish(DomainEvent::VerificationCompleted {
            message_id: req.message_id,
            discrepancy_count,
        });

        Ok(VerificationOutcome {
            final_content,
            report,
        })
    }

    async fn plan_questions(
        &self,
        model_id: Option<String>,
        draft: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, VerifyError> {
        let max_q = self.config.max_questions.clamp(1, 8);
        let msgs = vec![
            ChatPromptMessage {
                role: "system".to_owned(),
                content: format!(
                    "Extract up to {max_q} atomic factual verification questions needed to fact-check the draft. Respond strictly as JSON {{\"questions\": [\"...\"]}} (or {{\"questions\": []}} if no factual claims require checking)."
                ),
            },
            ChatPromptMessage {
                role: "user".to_owned(),
                content: draft.to_owned(),
            },
        ];
        let raw = self
            .complete_step("step2_plan_questions", model_id, msgs, true, cancel)
            .await?;
        parse_questions_json(&raw, max_q).map_err(|details| VerifyError::EngineStep {
            step: "step2_plan_questions",
            details,
        })
    }

    async fn answer_question_blindly(
        &self,
        req: &VerifyTurnRequest,
        question: &str,
        cancel: &CancellationToken,
    ) -> Result<VerificationQa, VerifyError> {
        let cap = self.config.max_evidence_per_question.clamp(1, 10);
        let user_text = req
            .prompt_messages
            .iter()
            .rfind(|m| m.role == "user")
            .map_or("", |m| m.content.as_str());
        let force_hist = query_asks_for_history(user_text) || query_asks_for_history(question);
        let bundle = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(VerifyError::Cancelled),
            res = self.memory.recall_evidence_for_verify(req.persona_id, question, cap, force_hist) => res?,
        };

        let fact_pairs = bundle_to_evidence_pairs(&bundle, cap);
        let (evidence_snippets, evidence_sources) = build_blind_evidence(
            cap,
            fact_pairs,
            &req.app_data_evidence,
            &req.recent_history,
            user_text,
        );

        let formatted_evidence = if evidence_snippets.is_empty() {
            "(No supporting evidence found in memory, library, or conversation history.)".to_owned()
        } else {
            evidence_snippets
                .iter()
                .zip(evidence_sources.iter())
                .map(|(txt, src)| format!("[{src}] {txt}"))
                .collect::<Vec<_>>()
                .join("\n")
        };

        // Draft is strictly omitted here so independent verification cannot suffer confirmation bias.
        let msgs = vec![
            ChatPromptMessage {
                role: "system".to_owned(),
                content: "Answer the verification question using ONLY the provided evidence. If the evidence does not establish the answer, state 'Insufficient evidence'."
                    .to_owned(),
            },
            ChatPromptMessage {
                role: "user".to_owned(),
                content: format!("Question: {question}\n\nEvidence:\n{formatted_evidence}"),
            },
        ];

        let independent_answer = self
            .complete_step(
                "step3_independent_answer",
                req.model_id.clone(),
                msgs,
                false,
                cancel,
            )
            .await?;

        Ok(VerificationQa {
            question: question.to_owned(),
            evidence_snippets,
            evidence_sources,
            independent_answer,
        })
    }

    async fn cross_check(
        &self,
        model_id: Option<String>,
        draft: &str,
        qa_items: &[VerificationQa],
        cancel: &CancellationToken,
    ) -> Result<Vec<VerificationDiscrepancy>, VerifyError> {
        let qa_summary = qa_items
            .iter()
            .enumerate()
            .map(|(i, qa)| {
                format!(
                    "Q{}: {}\nEvidence Answer: {}\nSources: {}",
                    i + 1,
                    qa.question,
                    qa.independent_answer,
                    qa.evidence_sources.join(", ")
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");

        let msgs = vec![
            ChatPromptMessage {
                role: "system".to_owned(),
                content: "Compare the Draft against the Independent Answers. Flag any unsupported claims or contradictions as JSON {\"discrepancies\": [{\"claim\":\"...\",\"expected_from_evidence\":\"...\",\"severity\":\"minor|unsupported|contradiction\",\"evidence_refs\":[\"...\"]}]}. Return {\"discrepancies\": []} when fully supported.".to_owned(),
            },
            ChatPromptMessage {
                role: "user".to_owned(),
                content: format!("Draft:\n{draft}\n\nIndependent Verification:\n{qa_summary}"),
            },
        ];

        let raw = self
            .complete_step("step4_cross_check", model_id, msgs, true, cancel)
            .await?;
        parse_cross_check_json(&raw).map_err(|details| VerifyError::EngineStep {
            step: "step4_cross_check",
            details,
        })
    }

    async fn revise_draft(
        &self,
        model_id: Option<String>,
        prompt_messages: &[ChatPromptMessage],
        draft: &str,
        qa_items: &[VerificationQa],
        discrepancies: &[VerificationDiscrepancy],
        cancel: &CancellationToken,
    ) -> Result<String, VerifyError> {
        let msgs = build_revise_messages(prompt_messages, draft, qa_items, discrepancies);
        self.complete_step("step6_revise", model_id, msgs, false, cancel)
            .await
    }

    async fn complete_step(
        &self,
        step: &'static str,
        model_id: Option<String>,
        messages: Vec<ChatPromptMessage>,
        json_mode: bool,
        cancel: &CancellationToken,
    ) -> Result<String, VerifyError> {
        check_cancel(cancel)?;
        let vcfg = companion_core::tuning::current_tuning().verify.clone();
        let token_cap = if matches!(step, "step1_draft" | "step6_revise") {
            let floor = if step == "step1_draft" {
                vcfg.step1_draft_max_tokens
            } else {
                vcfg.step6_revise_max_tokens
            };
            self.config.max_tokens_per_step.max(floor as u32).max(2048)
        } else {
            self.config
                .max_tokens_per_step
                .max(vcfg.max_tokens_per_step as u32)
                .max(512)
        };
        let req = ChatRequest {
            model: model_id,
            temperature: Some(if json_mode {
                0.0
            } else {
                vcfg.temperature.clamp(0.0, 1.0) as f32
            }),
            max_completion_tokens: Some(token_cap),
            presence_penalty: (!json_mode).then_some(0.4),
            stop: default_chat_stop_sequences(),
            ..ChatRequest::new(messages)
        };
        let fut = self.client.chat_complete(req);
        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(VerifyError::Cancelled),
            res = fut => res.map_err(|e| VerifyError::EngineStep { step, details: e.to_string() })?,
        };
        if resp.content.trim().is_empty() {
            return Err(VerifyError::EngineStep {
                step,
                details: "empty visible content (reasoning token budget exhausted)".to_owned(),
            });
        }
        Ok(resp.content)
    }
}

fn check_cancel(cancel: &CancellationToken) -> Result<(), VerifyError> {
    if cancel.is_cancelled() {
        Err(VerifyError::Cancelled)
    } else {
        Ok(())
    }
}

async fn emit_stage(
    tx: &Option<mpsc::Sender<VerifyStage>>,
    stage: VerifyStage,
    cancel: &CancellationToken,
) {
    if let Some(sender) = tx {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {}
            _ = sender.send(stage) => {}
        }
    }
}
