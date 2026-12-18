//! Continuous long-session scalability workload (`10`, `50`, `100`, `250`, `500` turns).

use std::time::Instant;

use companion::AppRuntime;
use companion_core::AppConfig;
use companion_core::perf::{LifecycleStage, TurnLifecycleTrace};
use companion_core::tuning::global_telemetry;
use serde::Serialize;

use crate::metrics::{
    UiEventRouter, calc_stats, cpu_pct, sample_proc, sqlite_bytes, wait_slots_idle,
};
use crate::workloads_baseline::{TurnSample, execute_companion_turn};

#[derive(Debug, Clone, Serialize)]
pub(crate) struct LongSessionCheckpoint {
    pub turn: usize,
    pub ttft_mean_ms: f64,
    pub decode_tok_s_mean: f64,
    pub itl_p50_ms: f64,
    pub itl_p95_ms: f64,
    pub session_lookup_ms: f64,
    pub memory_retrieval_ms: f64,
    pub context_assembly_ms: f64,
    pub token_counting_ms: f64,
    pub prompt_construction_ms: f64,
    pub history_loaded: usize,
    pub history_retained: usize,
    pub truncated_turns: usize,
    pub db_bytes: u64,
    pub rss_kib: u64,
    pub hwm_kib: u64,
    pub cpu_pct: Option<f64>,
    pub alive_tokio_tasks: usize,
    pub emotion_pad: [f32; 3],
    pub persona_consistent: bool,
    pub ema_token_est_rel_err: f64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct LongSessionReport {
    pub total_turns: usize,
    pub failed_turns: usize,
    pub total_wall_s: f64,
    pub checkpoints: Vec<LongSessionCheckpoint>,
}

fn mean_stage_ms(traces: &[TurnLifecycleTrace], stage: LifecycleStage) -> f64 {
    let vals: Vec<f64> = traces
        .iter()
        .flat_map(|t| t.stages.iter())
        .filter(|s| s.stage == stage)
        .map(|s| s.elapsed_ns as f64 / 1_000_000.0)
        .collect();
    if vals.is_empty() {
        0.0
    } else {
        vals.iter().sum::<f64>() / vals.len() as f64
    }
}

pub(crate) fn run_long_session(
    url: &str,
    model_id: &str,
    max_turns: usize,
    checkpoints: &[usize],
) -> Result<LongSessionReport, String> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let db_path = tmp.path().join("long-session.db");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = url.to_owned();
    cfg.engine.model_id = Some(model_id.to_owned());
    cfg.engine.max_context_tokens = Some(1024);
    cfg.storage.database_path = db_path.clone();
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("lib");

    let (app, mut bridge) = AppRuntime::start(cfg)?;
    let event_rx = bridge.event_rx.take().ok_or("missing event_rx")?;
    let router = app.block_on(async { UiEventRouter::spawn(event_rx) });
    let cid = app.block_on(router.wait_ready())?;
    let mut conv_rx = router.subscribe_conversation(cid);
    let init_pid = app.persona_manager().active_persona_id();
    let perf = app.perf_recorder();

    // Limit generation length to keep 500 full live turns realistic within a few minutes while testing history accumulation.
    let mut tcfg = (*companion_core::tuning::current_tuning()).clone();
    let prev_max_tok = tcfg.engine.chat_max_completion_tokens;
    tcfg.engine.chat_max_completion_tokens = 48;
    companion_core::tuning::install_tuning(tcfg.clone());

    let mut cp_reports = Vec::new();
    let mut window_samples: Vec<TurnSample> = Vec::with_capacity(16);
    let mut failed_turns = 0_usize;
    let total_t0 = Instant::now();
    let mut window_proc = sample_proc();
    let mut window_t0 = Instant::now();
    perf.clear();

    for turn in 1..=max_turns {
        let prompt = format!(
            "Turn {turn}: Reply in at most 8 words summarizing checkpoint shard {}.",
            turn % 17
        );
        if checkpoints.contains(&(turn + 4)) {
            app.block_on(wait_slots_idle(url));
            perf.clear();
            window_samples.clear();
            window_proc = sample_proc();
            window_t0 = Instant::now();
        }
        match app.block_on(execute_companion_turn(
            &bridge.cmd_tx,
            &mut conv_rx,
            cid,
            &prompt,
        )) {
            Ok(s) => window_samples.push(s),
            Err(_) => failed_turns += 1,
        }

        if checkpoints.contains(&turn) {
            let now_proc = sample_proc();
            let wall = window_t0.elapsed();
            let traces = perf.snapshot_traces();
            let ttfts: Vec<f64> = window_samples.iter().map(|s| s.ttft_ms).collect();
            let decs: Vec<f64> = window_samples.iter().map(|s| s.decode_tok_s).collect();
            let itls: Vec<f64> = window_samples
                .iter()
                .flat_map(|s| s.itl_ms.iter().copied())
                .collect();
            let itl_s = calc_stats(&itls);
            let last_tr = traces.last();
            let h_loaded = last_tr.map_or(0, |t| t.history_loaded);
            let h_retained = last_tr.map_or(0, |t| t.history_retained);
            let snap = app.persona_manager().active_snapshot();
            let pad = snap.emotion_inspector.pad;
            let pid_ok = snap.persona.id == init_pid && pad.iter().all(|v| v.is_finite());
            let alive = app.block_on(async {
                tokio::runtime::Handle::current()
                    .metrics()
                    .num_alive_tasks()
            });
            let telem = global_telemetry().snapshot();
            let cp = LongSessionCheckpoint {
                turn,
                ttft_mean_ms: calc_stats(&ttfts).mean,
                decode_tok_s_mean: calc_stats(&decs).mean,
                itl_p50_ms: itl_s.median,
                itl_p95_ms: itl_s.p95,
                session_lookup_ms: mean_stage_ms(&traces, LifecycleStage::SessionLookup),
                memory_retrieval_ms: mean_stage_ms(&traces, LifecycleStage::MemoryRetrieval),
                context_assembly_ms: mean_stage_ms(&traces, LifecycleStage::ContextAssembly),
                token_counting_ms: mean_stage_ms(&traces, LifecycleStage::TokenCounting),
                prompt_construction_ms: mean_stage_ms(&traces, LifecycleStage::PromptConstruction),
                history_loaded: h_loaded,
                history_retained: h_retained,
                truncated_turns: h_loaded.saturating_sub(h_retained),
                db_bytes: sqlite_bytes(&db_path),
                rss_kib: now_proc.rss_kib,
                hwm_kib: now_proc.hwm_kib,
                cpu_pct: cpu_pct(window_proc, now_proc, wall),
                alive_tokio_tasks: alive,
                emotion_pad: pad,
                persona_consistent: pid_ok,
                ema_token_est_rel_err: telem.ema_token_est_rel_err,
            };
            println!(
                "  [LongSession turn={turn}] ttft={:.1}ms dec={:.2}tok/s hist={}/{} ctx={:.3}ms rss={}KiB db={}B",
                cp.ttft_mean_ms,
                cp.decode_tok_s_mean,
                cp.history_retained,
                cp.history_loaded,
                cp.context_assembly_ms,
                cp.rss_kib,
                cp.db_bytes
            );
            cp_reports.push(cp);
        }
    }

    tcfg.engine.chat_max_completion_tokens = prev_max_tok;
    companion_core::tuning::install_tuning(tcfg);
    let total_wall_s = total_t0.elapsed().as_secs_f64();
    router.abort();
    app.shutdown();

    Ok(LongSessionReport {
        total_turns: max_turns,
        failed_turns,
        total_wall_s,
        checkpoints: cp_reports,
    })
}
