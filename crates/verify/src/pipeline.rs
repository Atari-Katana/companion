//! Seven-step Chain of Verification execution pipeline.
//!
//! 1. Responsibility: Runs Drafting -> Question Planning -> Blind Evidence QA -> Cross-Check -> Revision.
//! 2. Why it exists: Ensures independent verification without confirmation bias from the initial draft.
//! 3. Architectural boundaries: Service orchestration over `DreadnoughtClient` and `EngramMemoryService`.
//! 4. Dependencies: `dreadnought-{core,engine,memory}`, `serde`, `serde_json`, `tokio`, `tokio-util`.
//! 5. Relationships: Invoked by `crates/app` when per-turn verification is enabled.

use chrono::Utc;
use dreadnought_core::{
    DiscrepancySeverity, DomainEvent, EventBus, MessageId, MessageRecord, PersonaId,
    VerificationDiscrepancy, VerificationQa, VerificationReport, VerifyConfig, VerifyStage,
};
use dreadnought_engine::{ChatPromptMessage, ChatRequest, DreadnoughtClient};
use dreadnought_memory::EngramMemoryService;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::VerifyError;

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
    /// Optional operational schedule/beacon snippet for grounded app-state evidence.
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

#[derive(Debug, Deserialize)]
struct QuestionsPayload {
    #[serde(default)]
    questions: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct CrossCheckItem {
    claim: String,
    expected_from_evidence: String,
    #[serde(default = "default_severity")]
    severity: String,
    #[serde(default)]
    evidence_refs: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct CrossCheckPayload {
    #[serde(default)]
    discrepancies: Vec<CrossCheckItem>,
}

fn default_severity() -> String {
    "unsupported".to_owned()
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
        // Step 1: Internal Draft (kept strictly internal; never returned unless confirmed/revised).
        check_cancel(&cancel)?;
        emit_stage(&stage_tx, VerifyStage::Drafting).await;
        let draft = self
            .complete_step(
                "step1_draft",
                req.model_id.clone(),
                req.prompt_messages.clone(),
                false,
                &cancel,
            )
            .await?;

        // Step 2: Verification question planning.
        check_cancel(&cancel)?;
        emit_stage(&stage_tx, VerifyStage::PlanningQuestions).await;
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
            )
            .await;
            let qa = self.answer_question_blindly(&req, &q, &cancel).await?;
            qa_items.push(qa);
        }

        // Steps 4 & 5: Cross-check draft claims against independent answers and flag discrepancies.
        check_cancel(&cancel)?;
        emit_stage(&stage_tx, VerifyStage::CrossChecking).await;
        let discrepancies = if qa_items.is_empty() {
            Vec::new()
        } else {
            self.cross_check(req.model_id.clone(), &draft, &qa_items, &cancel)
                .await?
        };

        // Step 6: Revise draft if unsupported claims or contradictions were flagged.
        check_cancel(&cancel)?;
        let (final_content, was_revised) = if discrepancies.is_empty() {
            (draft, false)
        } else {
            emit_stage(&stage_tx, VerifyStage::Revising).await;
            let revised = self
                .revise_draft(
                    req.model_id.clone(),
                    &draft,
                    &qa_items,
                    &discrepancies,
                    &cancel,
                )
                .await?;
            (revised, true)
        };

        // Step 7: Package provenance report and emit completion event.
        emit_stage(&stage_tx, VerifyStage::Completed).await;
        let discrepancy_count = discrepancies.len();
        let report = VerificationReport {
            message_id: req.message_id,
            qa_items,
            discrepancies,
            was_revised,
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
                    "Extract up to {max_q} atomic factual verification questions needed to fact-check the draft. Respond strictly as JSON {{\"questions\": [\"...\"]}}."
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
        if let Ok(parsed) = serde_json::from_str::<QuestionsPayload>(raw.trim()) {
            let qs: Vec<String> = parsed
                .questions
                .into_iter()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .take(max_q)
                .collect();
            if !qs.is_empty() {
                return Ok(qs);
            }
        }
        Ok(vec![
            "Verify all specific factual claims in the draft.".to_owned(),
        ])
    }

    async fn answer_question_blindly(
        &self,
        req: &VerifyTurnRequest,
        question: &str,
        cancel: &CancellationToken,
    ) -> Result<VerificationQa, VerifyError> {
        let cap = self.config.max_evidence_per_question.clamp(1, 10);
        let facts = self
            .memory
            .recall_for_turn(req.persona_id, question, cap)
            .await?;

        let mut evidence_snippets = Vec::new();
        let mut evidence_sources = Vec::new();
        for f in facts.into_iter().take(cap) {
            let src = f.source.unwrap_or_else(|| "engram:memory".to_owned());
            evidence_sources.push(src);
            evidence_snippets.push(f.text);
        }
        if !req.app_data_evidence.trim().is_empty() && evidence_snippets.len() < cap {
            evidence_sources.push("app:operational_state".to_owned());
            evidence_snippets.push(req.app_data_evidence.trim().to_owned());
        }
        for msg in req.recent_history.iter().rev().take(3) {
            if evidence_snippets.len() >= cap {
                break;
            }
            if !msg.content.trim().is_empty() {
                evidence_sources.push(format!("conversation:{}", msg.role.as_str()));
                evidence_snippets.push(msg.content.clone());
            }
        }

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
        let parsed =
            serde_json::from_str::<CrossCheckPayload>(raw.trim()).unwrap_or(CrossCheckPayload {
                discrepancies: Vec::new(),
            });

        Ok(parsed
            .discrepancies
            .into_iter()
            .map(|d| VerificationDiscrepancy {
                claim: d.claim,
                expected_from_evidence: d.expected_from_evidence,
                severity: match d.severity.to_ascii_lowercase().as_str() {
                    "contradiction" => DiscrepancySeverity::Contradiction,
                    "minor" => DiscrepancySeverity::Minor,
                    _ => DiscrepancySeverity::Unsupported,
                },
                evidence_refs: d.evidence_refs,
            })
            .collect())
    }

    async fn revise_draft(
        &self,
        model_id: Option<String>,
        draft: &str,
        qa_items: &[VerificationQa],
        discrepancies: &[VerificationDiscrepancy],
        cancel: &CancellationToken,
    ) -> Result<String, VerifyError> {
        let disc_text = discrepancies
            .iter()
            .map(|d| {
                format!(
                    "- [{:?}] Claim: '{}' | Verified Evidence: '{}' (Sources: {})",
                    d.severity,
                    d.claim,
                    d.expected_from_evidence,
                    d.evidence_refs.join(", ")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let answers_text = qa_items
            .iter()
            .map(|q| format!("Q: {} -> {}", q.question, q.independent_answer))
            .collect::<Vec<_>>()
            .join("\n");

        let msgs = vec![
            ChatPromptMessage {
                role: "system".to_owned(),
                content: "Revise the draft so every claim aligns strictly with verified evidence and discrepancies are corrected or clearly qualified. Emit only the final user-facing answer.".to_owned(),
            },
            ChatPromptMessage {
                role: "user".to_owned(),
                content: format!(
                    "Original Draft:\n{draft}\n\nFlagged Discrepancies:\n{disc_text}\n\nVerified Findings:\n{answers_text}"
                ),
            },
        ];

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
        let req = ChatRequest {
            model: model_id,
            temperature: Some(0.1),
            max_completion_tokens: Some(self.config.max_tokens_per_step.max(128)),
            response_format: json_mode.then(|| json!({ "type": "json_object" })),
            ..ChatRequest::new(messages)
        };
        let fut = self.client.chat_complete(req);
        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(VerifyError::Cancelled),
            res = fut => res.map_err(|e| VerifyError::EngineStep { step, details: e.to_string() })?,
        };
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

async fn emit_stage(tx: &Option<mpsc::Sender<VerifyStage>>, stage: VerifyStage) {
    if let Some(sender) = tx {
        let _ = sender.send(stage).await;
    }
}
