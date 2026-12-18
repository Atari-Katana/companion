//! Concurrent conversation scalability workload (`1`, `2`, `4`, `8` live conversations).

use std::sync::Arc;
use std::time::{Duration, Instant};

use companion::AppRuntime;
use companion_core::perf::LifecycleStage;
use companion_core::{AppConfig, ConversationId};
use companion_ui::UiCommand;
use serde::Serialize;
use tokio::sync::Barrier;

use crate::metrics::{
    DistStats, UiEventRouter, calc_stats, cpu_pct, sample_proc, sqlite_bytes, wait_slots_idle,
};
use crate::workloads_baseline::execute_companion_turn;

const TURNS_PER_CONV: usize = 4;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ConcurrencyLevelReport {
    pub concurrency: usize,
    pub total_turns: usize,
    pub succeeded_turns: usize,
    pub failed_or_cancelled_turns: usize,
    pub wall_s: f64,
    pub total_tokens: u64,
    pub aggregate_e2e_tok_s: f64,
    pub per_conv_decode_tok_s: DistStats,
    pub ttft_ms: DistStats,
    pub total_latency_ms: DistStats,
    pub itl_p50_ms: f64,
    pub itl_p95_ms: f64,
    pub itl_p99_ms: f64,
    pub queue_wait_mean_ms: f64,
    pub queue_wait_p95_ms: f64,
    pub post_turn_survived: usize,
    pub post_turn_cancelled: usize,
    pub rss_before_kib: u64,
    pub rss_after_kib: u64,
    pub cpu_pct: Option<f64>,
    pub db_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ConcurrencyWorkloadReport {
    pub levels: Vec<ConcurrencyLevelReport>,
}

pub(crate) fn run_concurrency_suite(
    url: &str,
    model_id: &str,
    levels: &[usize],
) -> Result<ConcurrencyWorkloadReport, String> {
    let mut out = Vec::with_capacity(levels.len());
    for &n in levels {
        out.push(run_single_level(url, model_id, n)?);
    }
    Ok(ConcurrencyWorkloadReport { levels: out })
}

fn run_single_level(
    url: &str,
    model_id: &str,
    concurrency: usize,
) -> Result<ConcurrencyLevelReport, String> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let db_path = tmp.path().join(format!("conc-{concurrency}.db"));
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = url.to_owned();
    cfg.engine.model_id = Some(model_id.to_owned());
    cfg.storage.database_path = db_path.clone();
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("lib");

    let (app, mut bridge) = AppRuntime::start(cfg)?;
    let event_rx = bridge.event_rx.take().ok_or("missing event_rx")?;
    let router = app.block_on(async { UiEventRouter::spawn(event_rx) });
    let first_cid = app.block_on(router.wait_ready())?;
    let mut new_conv_rx = router.subscribe_new_conversations();

    let mut convs: Vec<(ConversationId, _)> =
        vec![(first_cid, router.subscribe_conversation(first_cid))];
    for _ in 1..concurrency {
        app.block_on(bridge.cmd_tx.send(UiCommand::NewConversation))
            .map_err(|e| e.to_string())?;
        let cid = app
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), new_conv_rx.recv()).await
            })
            .map_err(|_| "timeout creating concurrent conversation".to_owned())?
            .ok_or("new_conv_rx closed")?;
        convs.push((cid, router.subscribe_conversation(cid)));
    }
    let perf = app.perf_recorder();
    perf.clear();
    app.block_on(wait_slots_idle(url));

    let before = sample_proc();
    let t0 = Instant::now();
    let barrier = Arc::new(Barrier::new(concurrency));

    let results = app.block_on(async {
        let mut handles = Vec::with_capacity(concurrency);
        for (idx, (cid, mut rx)) in convs.into_iter().enumerate() {
            let cmd_tx = bridge.cmd_tx.clone();
            let bar = Arc::clone(&barrier);
            handles.push(tokio::spawn(async move {
                bar.wait().await;
                let mut ok_samples = Vec::new();
                let mut failures = 0_usize;
                for turn in 0..TURNS_PER_CONV {
                    let prompt = format!(
                        "Worker {idx} turn {turn}: Summarize lock-free queues in 20 words."
                    );
                    match execute_companion_turn(&cmd_tx, &mut rx, cid, &prompt).await {
                        Ok(s) => ok_samples.push(s),
                        Err(_) => failures += 1,
                    }
                }
                (ok_samples, failures)
            }));
        }
        let mut all_samples = Vec::new();
        let mut total_failures = 0_usize;
        for h in handles {
            match h.await {
                Ok((s, f)) => {
                    all_samples.extend(s);
                    total_failures += f;
                }
                Err(_) => total_failures += TURNS_PER_CONV,
            }
        }
        (all_samples, total_failures)
    });

    let wall = t0.elapsed();
    let after = sample_proc();
    app.block_on(wait_slots_idle(url));
    // Give post-turn extraction a moment to report survival.
    app.block_on(async { tokio::time::sleep(Duration::from_millis(800)).await });

    let traces = perf.snapshot_traces();
    let mut queue_waits = Vec::with_capacity(traces.len());
    let mut post_ok = 0_usize;
    let mut post_cancel = 0_usize;
    for tr in &traces {
        for st in &tr.stages {
            if st.stage == LifecycleStage::MessageIngestion {
                queue_waits.push(st.queue_wait_ns as f64 / 1_000_000.0);
            } else if st.stage == LifecycleStage::MemoryPersistence {
                if st.cancelled {
                    post_cancel += 1;
                } else if st.ok {
                    post_ok += 1;
                }
            }
        }
    }

    let (samples, failures) = results;
    let ttfts: Vec<f64> = samples.iter().map(|s| s.ttft_ms).collect();
    let decs: Vec<f64> = samples.iter().map(|s| s.decode_tok_s).collect();
    let tots: Vec<f64> = samples.iter().map(|s| s.total_ms).collect();
    let itls: Vec<f64> = samples
        .iter()
        .flat_map(|s| s.itl_ms.iter().copied())
        .collect();
    let itl_s = calc_stats(&itls);
    let q_s = calc_stats(&queue_waits);
    let total_tokens: u64 = samples.iter().map(|s| u64::from(s.tokens)).sum();
    let db_b = sqlite_bytes(&db_path);

    router.abort();
    app.shutdown();

    Ok(ConcurrencyLevelReport {
        concurrency,
        total_turns: concurrency * TURNS_PER_CONV,
        succeeded_turns: samples.len(),
        failed_or_cancelled_turns: failures,
        wall_s: wall.as_secs_f64(),
        total_tokens,
        aggregate_e2e_tok_s: if wall.as_secs_f64() > 0.0 {
            total_tokens as f64 / wall.as_secs_f64()
        } else {
            0.0
        },
        per_conv_decode_tok_s: calc_stats(&decs),
        ttft_ms: calc_stats(&ttfts),
        total_latency_ms: calc_stats(&tots),
        itl_p50_ms: itl_s.median,
        itl_p95_ms: itl_s.p95,
        itl_p99_ms: itl_s.p99,
        queue_wait_mean_ms: q_s.mean,
        queue_wait_p95_ms: q_s.p95,
        post_turn_survived: post_ok,
        post_turn_cancelled: post_cancel,
        rss_before_kib: before.rss_kib,
        rss_after_kib: after.rss_kib,
        cpu_pct: cpu_pct(before, after, wall),
        db_bytes: db_b,
    })
}
