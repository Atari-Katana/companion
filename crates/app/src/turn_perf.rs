//! Per-turn 17-stage request lifecycle instrumentation tracker and context-gathering probe.
//!
//! 1. Responsibility: Records monotonic timings across turn execution without leaking PII or exceeding file-size limits.
//! 2. Why it exists: Keeps `turn_runner.rs` <= 500 lines and ensures inclusive/exclusive accounting across nested stages.
//! 3. Architectural boundaries: Application pipeline helper (`companion` crate).
//! 4. Dependencies: `companion_core::perf`, `companion_context`, `companion_engine::StreamTimingSink`.
//! 5. Relationships: Invoked by `turn_runner.rs`, `turn_lifecycle.rs`, and `agent_runner.rs`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use chrono::Utc;
use companion_core::perf::{
    LifecycleStage, PerfRecorder, StageTiming, TurnLifecycleTrace, elapsed_ns, offset_ns,
};
use companion_core::tuning::TuningConfig;
use companion_core::{ConversationId, MessageRecord, PersonaId, TurnId};
use companion_engine::StreamTimingSink;
use engram::{Fact, TokenEstimator};

use crate::commands::CommandContext;

/// Zero-overhead `TokenEstimator` wrapper accumulating nanoseconds spent token counting.
pub(crate) struct CountingTokenEstimator<'a, E: TokenEstimator> {
    inner: &'a E,
    t0: Instant,
    first_start_ns: AtomicU64,
    last_end_ns: AtomicU64,
    accum_ns: AtomicU64,
}

impl<'a, E: TokenEstimator> CountingTokenEstimator<'a, E> {
    pub(crate) fn new(inner: &'a E, t0: Instant) -> Self {
        Self {
            inner,
            t0,
            first_start_ns: AtomicU64::new(u64::MAX),
            last_end_ns: AtomicU64::new(0),
            accum_ns: AtomicU64::new(0),
        }
    }

    pub(crate) fn summary(&self) -> (u64, u64, u64) {
        let raw_start = self.first_start_ns.load(Ordering::Relaxed);
        let start = if raw_start == u64::MAX { 0 } else { raw_start };
        let end = self.last_end_ns.load(Ordering::Relaxed).max(start);
        (start, end, self.accum_ns.load(Ordering::Relaxed))
    }
}

impl<E: TokenEstimator> TokenEstimator for CountingTokenEstimator<'_, E> {
    fn estimate(&self, text: &str) -> usize {
        let s = Instant::now();
        let tok = self.inner.estimate(text);
        let e = Instant::now();
        let _ = self.first_start_ns.compare_exchange(
            u64::MAX,
            offset_ns(self.t0, s),
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
        self.last_end_ns.store(offset_ns(self.t0, e), Ordering::Relaxed);
        self.accum_ns.fetch_add(
            elapsed_ns(e.saturating_duration_since(s)),
            Ordering::Relaxed,
        );
        tok
    }
}

/// Summary metadata recorded at turn finalization without holding prompt text.
#[derive(Debug, Clone)]
pub(crate) struct TurnTraceMeta {
    pub mode: &'static str,
    pub ok: bool,
    pub cancelled: bool,
    pub prompt_tokens: Option<u32>,
    pub completion_tokens: Option<u32>,
    pub recalled_facts: usize,
    pub history_loaded: usize,
    pub history_retained: usize,
}

/// Mutable per-turn collector assembling all 17 `LifecycleStage` measurements.
pub(crate) struct TurnPerfTracker {
    pub turn_id: TurnId,
    pub conversation_id: ConversationId,
    pub persona_id: PersonaId,
    pub t0: Instant,
    enabled: bool,
    stages: Vec<StageTiming>,
    session_start: Option<Instant>,
    session_accum_ns: u64,
    pre_inf_end_ns: u64,
}

impl TurnPerfTracker {
    pub(crate) fn new(
        recorder: &PerfRecorder,
        turn_id: TurnId,
        conversation_id: ConversationId,
        persona_id: PersonaId,
        enqueue_at: Instant,
    ) -> Self {
        let enabled = recorder.is_enabled();
        let mut stages = Vec::with_capacity(if enabled { 17 } else { 0 });
        if enabled {
            let now = Instant::now();
            let q_ns = offset_ns(enqueue_at, now);
            stages.push(StageTiming {
                stage: LifecycleStage::MessageIngestion,
                start_ns: 0,
                end_ns: q_ns,
                elapsed_ns: q_ns,
                exclusive_ns: q_ns,
                ok: true,
                cancelled: false,
                queue_wait_ns: q_ns,
                op_id: Some("lane_queue".to_owned()),
            });
        }
        Self {
            turn_id,
            conversation_id,
            persona_id,
            t0: enqueue_at,
            enabled,
            stages,
            session_start: None,
            session_accum_ns: 0,
            pre_inf_end_ns: 0,
        }
    }

    pub(crate) fn add_session_span(&mut self, start: Instant, end: Instant) {
        if !self.enabled {
            return;
        }
        if self.session_start.is_none() {
            self.session_start = Some(start);
        }
        self.session_accum_ns = self
            .session_accum_ns
            .saturating_add(elapsed_ns(end.saturating_duration_since(start)));
    }

    pub(crate) fn flush_session_stage(&mut self, end: Instant, ok: bool, cancelled: bool) {
        if !self.enabled {
            return;
        }
        let s_ns = self
            .session_start
            .map_or_else(|| offset_ns(self.t0, end), |s| offset_ns(self.t0, s));
        let e_ns = offset_ns(self.t0, end).max(s_ns);
        let active = self.session_accum_ns;
        self.stages.push(StageTiming {
            stage: LifecycleStage::SessionLookup,
            start_ns: s_ns,
            end_ns: e_ns,
            elapsed_ns: active,
            exclusive_ns: active,
            ok,
            cancelled,
            queue_wait_ns: 0,
            op_id: Some("user_write_rename_history".to_owned()),
        });
    }

    pub(crate) fn record_stage(
        &mut self,
        stage: LifecycleStage,
        start: Instant,
        end: Instant,
        ok: bool,
        cancelled: bool,
        op_id: &str,
    ) {
        if !self.enabled {
            return;
        }
        let s_ns = offset_ns(self.t0, start);
        let e_ns = offset_ns(self.t0, end).max(s_ns);
        let dur = e_ns.saturating_sub(s_ns);
        self.pre_inf_end_ns = self.pre_inf_end_ns.max(e_ns);
        self.stages.push(StageTiming {
            stage,
            start_ns: s_ns,
            end_ns: e_ns,
            elapsed_ns: dur,
            exclusive_ns: dur,
            ok,
            cancelled,
            queue_wait_ns: 0,
            op_id: Some(op_id.to_owned()),
        });
    }

    pub(crate) fn record_context_and_tokens<E: TokenEstimator>(
        &mut self,
        ctx_start: Instant,
        ctx_end: Instant,
        est: &CountingTokenEstimator<'_, E>,
    ) {
        if !self.enabled {
            return;
        }
        let cs = offset_ns(self.t0, ctx_start);
        let ce = offset_ns(self.t0, ctx_end).max(cs);
        let ctx_dur = ce.saturating_sub(cs);
        let (ts, te, tok_ns) = est.summary();
        let bounded_tok = tok_ns.min(ctx_dur);
        self.stages.push(StageTiming {
            stage: LifecycleStage::TokenCounting,
            start_ns: ts.max(cs),
            end_ns: te.min(ce).max(ts.max(cs)),
            elapsed_ns: tok_ns,
            exclusive_ns: tok_ns,
            ok: true,
            cancelled: false,
            queue_wait_ns: 0,
            op_id: Some("calibrated_estimator".to_owned()),
        });
        self.stages.push(StageTiming {
            stage: LifecycleStage::ContextAssembly,
            start_ns: cs,
            end_ns: ce,
            elapsed_ns: ctx_dur,
            exclusive_ns: ctx_dur.saturating_sub(bounded_tok),
            ok: true,
            cancelled: false,
            queue_wait_ns: 0,
            op_id: Some("assemble".to_owned()),
        });
        self.pre_inf_end_ns = self.pre_inf_end_ns.max(ce);
    }

    pub(crate) fn finish_and_record(
        mut self,
        recorder: &PerfRecorder,
        sink: Option<&StreamTimingSink>,
        first_delivered_at: Option<Instant>,
        finalize_start: Instant,
        finalize_end: Instant,
        meta: TurnTraceMeta,
    ) {
        if !self.enabled || !recorder.is_enabled() {
            return;
        }
        let fin_s = offset_ns(self.t0, finalize_start);
        let fin_e = offset_ns(self.t0, finalize_end).max(fin_s);

        let mut server_itl_us = Vec::new();
        let mut engine_overhead_us = Vec::new();
        let mut pre_inf_ns = self.pre_inf_end_ns.min(fin_s);
        let mut first_receipt_ns = None;
        let mut comp_ns = None;

        if let Some(s) = sink {
            let snap = s.snapshot();
            server_itl_us = snap.server_itl_us;
            engine_overhead_us = snap.engine_overhead_us;
            if snap.dispatch_start_ns > 0 {
                pre_inf_ns = snap.dispatch_start_ns;
            }
            first_receipt_ns = snap.first_token_receipt_ns;
            comp_ns = snap.completion_ns;
            self.stages.extend(s.to_stage_timings(meta.ok, meta.cancelled));
        }

        let ttft_ns = first_delivered_at.map(|d| offset_ns(self.t0, d));
        if let (Some(ft_del_ns), Some(ft_rcp_ns)) = (ttft_ns, first_receipt_ns) {
            let del_dur = ft_del_ns.saturating_sub(ft_rcp_ns);
            self.stages.push(StageTiming {
                stage: LifecycleStage::FirstTokenDelivery,
                start_ns: ft_rcp_ns,
                end_ns: ft_del_ns,
                elapsed_ns: del_dur,
                exclusive_ns: del_dur,
                ok: meta.ok,
                cancelled: meta.cancelled,
                queue_wait_ns: 0,
                op_id: Some("ui_delta_emit".to_owned()),
            });
            let sub_end = comp_ns.unwrap_or(fin_s).max(ft_del_ns);
            let sub_dur = sub_end.saturating_sub(ft_del_ns);
            self.stages.push(StageTiming {
                stage: LifecycleStage::SubsequentTokenDelivery,
                start_ns: ft_del_ns,
                end_ns: sub_end,
                elapsed_ns: sub_dur,
                exclusive_ns: sub_dur,
                ok: meta.ok,
                cancelled: meta.cancelled,
                queue_wait_ns: 0,
                op_id: Some("stream_decode_loop".to_owned()),
            });
            // Avoid double counting ResponseCompletion with SubsequentTokenDelivery in exclusive sums.
            for st in &mut self.stages {
                if st.stage == LifecycleStage::ResponseCompletion {
                    st.exclusive_ns = fin_s.saturating_sub(st.end_ns);
                }
            }
        }

        let fin_dur = fin_e.saturating_sub(fin_s);
        self.stages.push(StageTiming {
            stage: LifecycleStage::TurnFinalization,
            start_ns: fin_s,
            end_ns: fin_e,
            elapsed_ns: fin_dur,
            exclusive_ns: fin_dur,
            ok: meta.ok,
            cancelled: meta.cancelled,
            queue_wait_ns: 0,
            op_id: Some("db_complete_and_ui".to_owned()),
        });

        let trace = TurnLifecycleTrace {
            turn_id: self.turn_id,
            conversation_id: self.conversation_id,
            persona_id: self.persona_id,
            mode: meta.mode.to_owned(),
            ok: meta.ok,
            cancelled: meta.cancelled,
            prompt_tokens: meta.prompt_tokens,
            completion_tokens: meta.completion_tokens,
            recalled_facts: meta.recalled_facts,
            history_loaded: meta.history_loaded,
            history_retained: meta.history_retained,
            pre_inference_ns: pre_inf_ns,
            ttft_ns,
            total_ns: fin_e,
            server_itl_us,
            engine_overhead_us,
            stages: self.stages,
        };
        tracing::debug!(
            target: "companion::perf",
            turn_id = %trace.turn_id,
            conversation_id = %trace.conversation_id,
            persona_id = %trace.persona_id,
            mode = %trace.mode,
            ok = trace.ok,
            cancelled = trace.cancelled,
            pre_inference_us = trace.pre_inference_ns / 1_000,
            ttft_us = trace.ttft_ns.map(|v| v / 1_000),
            total_us = trace.total_ns / 1_000,
            recalled_facts = trace.recalled_facts,
            history_loaded = trace.history_loaded,
            history_retained = trace.history_retained,
            stage_count = trace.stages.len(),
            "turn_lifecycle_trace"
        );
        recorder.record_turn(trace);
    }
}

/// Appends Stage 17 (`MemoryPersistence`) for an asynchronous post-turn pipeline execution.
pub(crate) fn record_memory_persistence(
    recorder: &Arc<PerfRecorder>,
    turn_id: TurnId,
    t0: Instant,
    start: Instant,
    end: Instant,
    ok: bool,
    cancelled: bool,
    op_id: &str,
) {
    if !recorder.is_enabled() {
        return;
    }
    let s_ns = offset_ns(t0, start);
    let e_ns = offset_ns(t0, end).max(s_ns);
    let dur = e_ns.saturating_sub(s_ns);
    tracing::debug!(
        target: "companion::perf",
        %turn_id,
        stage = LifecycleStage::MemoryPersistence.as_str(),
        elapsed_us = dur / 1_000,
        ok,
        cancelled,
        op_id,
        "post_turn_stage"
    );
    recorder.append_post_turn_stages(
        turn_id,
        vec![StageTiming {
            stage: LifecycleStage::MemoryPersistence,
            start_ns: s_ns,
            end_ns: e_ns,
            elapsed_ns: dur,
            exclusive_ns: dur,
            ok,
            cancelled,
            queue_wait_ns: 0,
            op_id: Some(op_id.to_owned()),
        }],
    );
}

/// Concurrent pre-context loader recording `SessionLookup` (history) and `MemoryRetrieval` timings.
pub(crate) async fn gather_pre_context(
    ctx: &CommandContext,
    conversation_id: ConversationId,
    persona_id: PersonaId,
    text: &str,
    recall_cap: usize,
    tuning: &TuningConfig,
    perf: &mut TurnPerfTracker,
) -> (
    Result<Vec<MessageRecord>, companion_storage::StorageError>,
    Result<Vec<Fact>, String>,
    String,
    String,
) {
    let ((hist_res, hs, he), (rec_res, rs, re), (sch_res, ss, se), (sig_res, gs, ge)) =
        tokio::join!(
            async {
                let s = Instant::now();
                let r = ctx.repo.list_messages(conversation_id).await;
                (r, s, Instant::now())
            },
            async {
                let s = Instant::now();
                let r = ctx
                    .memory
                    .recall_for_turn(persona_id, text, recall_cap)
                    .await
                    .map_err(|e| e.to_string());
                (r, s, Instant::now())
            },
            async {
                let s = Instant::now();
                let r = ctx
                    .calendar
                    .format_upcoming_schedule(
                        Utc::now(),
                        tuning.operations.calendar_lookahead_hours as i64,
                    )
                    .await;
                (r, s, Instant::now())
            },
            async {
                let s = Instant::now();
                let r = ctx
                    .signals
                    .format_context_block(
                        persona_id,
                        tuning.operations.signals_context_token_budget as usize,
                    )
                    .await;
                (r, s, Instant::now())
            },
        );
    perf.add_session_span(hs, he);
    perf.flush_session_stage(he, hist_res.is_ok(), false);
    let mem_start = rs.min(ss).min(gs);
    let mem_end = re.max(se).max(ge);
    perf.record_stage(
        LifecycleStage::MemoryRetrieval,
        mem_start,
        mem_end,
        rec_res.is_ok(),
        false,
        "engram_schedule_signals",
    );
    (
        hist_res,
        rec_res,
        sch_res.unwrap_or_default(),
        sig_res.unwrap_or_default(),
    )
}
