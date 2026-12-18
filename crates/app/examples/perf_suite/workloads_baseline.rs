//! Baseline + 17-stage lifecycle workload runner (Direct Greedy, Direct Matched Sampling, Companion E2E).

use std::time::{Duration, Instant};

use companion::AppRuntime;
use companion_core::perf::{LifecycleReport, aggregate_traces};
use companion_core::tuning::current_tuning;
use companion_core::{AppConfig, ConversationId};
use companion_engine::{
    ChatPromptMessage, ChatRequest, DreadnoughtClient, StreamEvent, default_chat_stop_sequences,
};
use companion_ui::UiCommand;
use serde::Serialize;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::metrics::{
    DistStats, RoutedTurnEvent, UiEventRouter, calc_stats, cpu_pct, sample_proc, sqlite_bytes,
    wait_slots_idle,
};

const PROMPTS: [&str; 10] = [
    "Briefly explain lock-free ring buffers in under 80 words.",
    "Briefly explain SQLite WAL mode durability in under 80 words.",
    "Briefly compare epoll and io_uring in under 80 words.",
    "Briefly explain Rust memory ordering Acquire and Release in under 80 words.",
    "Briefly explain zero-copy I/O tradeoffs in under 80 words.",
    "Briefly describe B+ tree page splitting in under 80 words.",
    "Briefly compare MPSC bounded and unbounded channels in under 80 words.",
    "Briefly explain backpressure in async streaming in under 80 words.",
    "Briefly explain SIMD cosine similarity acceleration in under 80 words.",
    "Briefly explain copy-on-write snapshot isolation in under 80 words.",
];

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TurnSample {
    pub ttft_ms: f64,
    pub decode_tok_s: f64,
    pub e2e_tok_s: f64,
    pub total_ms: f64,
    pub itl_ms: Vec<f64>,
    pub tokens: u32,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct StreamSuiteSummary {
    pub label: String,
    pub iterations: usize,
    pub warmup: usize,
    pub ttft_ms: DistStats,
    pub decode_tok_s: DistStats,
    pub e2e_tok_s: DistStats,
    pub total_ms: DistStats,
    pub itl_p50_ms: f64,
    pub itl_p95_ms: f64,
    pub itl_p99_ms: f64,
    pub agg_decode_tok_s: f64,
    pub agg_e2e_tok_s: f64,
    pub total_tokens: u64,
    pub wall_s: f64,
    pub rss_before_kib: u64,
    pub rss_after_kib: u64,
    pub cpu_pct: Option<f64>,
    pub sqlite_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct BaselineAndLifecycleResult {
    pub direct_greedy: StreamSuiteSummary,
    pub direct_matched_sampling: StreamSuiteSummary,
    pub companion_e2e: StreamSuiteSummary,
    pub throughput_retention_vs_greedy_pct: f64,
    pub throughput_retention_vs_matched_pct: f64,
    pub ttft_overhead_vs_greedy_ms: f64,
    pub ttft_overhead_vs_matched_ms: f64,
    pub lifecycle_report: LifecycleReport,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn summarize_samples(
    label: &str,
    warmup: usize,
    samples: &[TurnSample],
    wall: Duration,
    rss_before_kib: u64,
    rss_after_kib: u64,
    cpu: Option<f64>,
    db_bytes: u64,
) -> StreamSuiteSummary {
    let ttfts: Vec<f64> = samples.iter().map(|s| s.ttft_ms).collect();
    let decs: Vec<f64> = samples.iter().map(|s| s.decode_tok_s).collect();
    let e2es: Vec<f64> = samples.iter().map(|s| s.e2e_tok_s).collect();
    let tots: Vec<f64> = samples.iter().map(|s| s.total_ms).collect();
    let mut itls: Vec<f64> = samples
        .iter()
        .flat_map(|s| s.itl_ms.iter().copied())
        .collect();
    let total_toks: u64 = samples.iter().map(|s| u64::from(s.tokens)).sum();
    let sum_dec_s: f64 = samples
        .iter()
        .map(|s| (s.total_ms - s.ttft_ms).max(1.0) / 1000.0)
        .sum();
    let sum_tot_s: f64 = samples.iter().map(|s| s.total_ms / 1000.0).sum();
    let itl_stats = calc_stats(&itls);
    itls.clear();

    StreamSuiteSummary {
        label: label.to_owned(),
        iterations: samples.len(),
        warmup,
        ttft_ms: calc_stats(&ttfts),
        decode_tok_s: calc_stats(&decs),
        e2e_tok_s: calc_stats(&e2es),
        total_ms: calc_stats(&tots),
        itl_p50_ms: itl_stats.median,
        itl_p95_ms: itl_stats.p95,
        itl_p99_ms: itl_stats.p99,
        agg_decode_tok_s: if sum_dec_s > 0.0 {
            total_toks as f64 / sum_dec_s
        } else {
            0.0
        },
        agg_e2e_tok_s: if sum_tot_s > 0.0 {
            total_toks as f64 / sum_tot_s
        } else {
            0.0
        },
        total_tokens: total_toks,
        wall_s: wall.as_secs_f64(),
        rss_before_kib,
        rss_after_kib,
        cpu_pct: cpu,
        sqlite_bytes: db_bytes,
    }
}

async fn run_direct_turn(
    client: &DreadnoughtClient,
    model_id: &str,
    prompt: &str,
    matched_sampling: bool,
) -> Result<TurnSample, String> {
    let mut req = ChatRequest::new(vec![
        ChatPromptMessage {
            role: "system".to_owned(),
            content: "You are a concise technical assistant.".to_owned(),
        },
        ChatPromptMessage {
            role: "user".to_owned(),
            content: prompt.to_owned(),
        },
    ]);
    req.model = Some(model_id.to_owned());
    req.max_completion_tokens = Some(128);
    if matched_sampling {
        let eng = &current_tuning().engine;
        req.temperature = Some(eng.chat_temperature as f32);
        req.top_p = Some(eng.chat_top_p as f32);
        req.presence_penalty = Some(eng.chat_presence_penalty as f32);
        req.frequency_penalty = Some(eng.chat_frequency_penalty as f32);
        req.stop = default_chat_stop_sequences();
    } else {
        req.temperature = Some(0.0);
        req.seed = Some(42);
    }

    let start = Instant::now();
    let mut rx = client
        .chat_stream(req, CancellationToken::new())
        .await
        .map_err(|e| format!("direct chat_stream failed: {e}"))?;
    let (mut first, mut last, mut itl_ms, mut chunks, mut usage_tok) =
        (None, None, Vec::new(), 0_u32, None);
    while let Some(ev) = rx.recv().await {
        match ev.map_err(|e| format!("stream error: {e}"))? {
            StreamEvent::ContentDelta(_) | StreamEvent::ReasoningDelta(_) => {
                let now = Instant::now();
                if first.is_none() {
                    first = Some(now);
                } else if let Some(prev) = last {
                    itl_ms.push(now.duration_since(prev).as_secs_f64() * 1000.0);
                }
                last = Some(now);
                chunks += 1;
            }
            StreamEvent::Usage {
                completion_tokens, ..
            } => usage_tok = Some(completion_tokens),
            StreamEvent::Finished { .. } => break,
            StreamEvent::Cancelled => return Err("direct stream cancelled".to_owned()),
        }
    }
    Ok(finish_turn_sample(
        start,
        first,
        itl_ms,
        usage_tok.unwrap_or(chunks).max(1),
    ))
}

pub(crate) fn finish_turn_sample(
    start: Instant,
    first: Option<Instant>,
    itl_ms: Vec<f64>,
    tokens: u32,
) -> TurnSample {
    let end = Instant::now();
    let total_s = end.duration_since(start).as_secs_f64().max(1e-6);
    let ttft_s = first.map_or(total_s, |f| f.duration_since(start).as_secs_f64());
    let decode_s = (total_s - ttft_s).max(1e-3);
    TurnSample {
        ttft_ms: ttft_s * 1000.0,
        decode_tok_s: if tokens > 1 {
            f64::from(tokens - 1) / decode_s
        } else {
            1.0 / decode_s
        },
        e2e_tok_s: f64::from(tokens) / total_s,
        total_ms: total_s * 1000.0,
        itl_ms,
        tokens,
    }
}

pub(crate) async fn execute_companion_turn(
    cmd_tx: &mpsc::Sender<UiCommand>,
    rx: &mut mpsc::UnboundedReceiver<RoutedTurnEvent>,
    cid: ConversationId,
    prompt: &str,
) -> Result<TurnSample, String> {
    let start = Instant::now();
    cmd_tx
        .send(UiCommand::SendMessage {
            conversation_id: cid,
            text: prompt.to_owned(),
        })
        .await
        .map_err(|e| format!("SendMessage failed: {e}"))?;

    let (mut first, mut last, mut itl_ms, mut chunks, mut tok) =
        (None, None, Vec::new(), 0_u32, None);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    while tokio::time::Instant::now() < deadline {
        let ev = tokio::time::timeout(Duration::from_secs(90), rx.recv())
            .await
            .map_err(|_| "timeout waiting for routed UiEvent".to_owned())?
            .ok_or_else(|| "routed event channel closed".to_owned())?;
        match ev {
            RoutedTurnEvent::Delta(now) => {
                if first.is_none() {
                    first = Some(now);
                } else if let Some(prev) = last {
                    itl_ms.push(now.duration_since(prev).as_secs_f64() * 1000.0);
                }
                last = Some(now);
                chunks += 1;
            }
            RoutedTurnEvent::Finished { token_count } => {
                tok = token_count;
                break;
            }
            RoutedTurnEvent::Cancelled => return Err("turn cancelled".to_owned()),
            RoutedTurnEvent::Error { error } => return Err(format!("StreamError: {error}")),
        }
    }
    if tok.is_none() && chunks == 0 {
        return Err("no tokens received before deadline".to_owned());
    }
    Ok(finish_turn_sample(
        start,
        first,
        itl_ms,
        tok.unwrap_or(chunks).max(1),
    ))
}

async fn run_direct_suite(
    client: &DreadnoughtClient,
    model_id: &str,
    label: &str,
    matched_sampling: bool,
    warmup: usize,
    iters: usize,
) -> Result<StreamSuiteSummary, String> {
    for w in 0..warmup {
        let _ = run_direct_turn(client, model_id, PROMPTS[w % 10], matched_sampling).await?;
    }
    let before = sample_proc();
    let t0 = Instant::now();
    let mut samples = Vec::with_capacity(iters);
    for i in 0..iters {
        let p = format!("Direct {i}: {}", PROMPTS[i % 10]);
        samples.push(run_direct_turn(client, model_id, &p, matched_sampling).await?);
    }
    let wall = t0.elapsed();
    let after = sample_proc();
    Ok(summarize_samples(
        label,
        warmup,
        &samples,
        wall,
        before.rss_kib,
        after.rss_kib,
        cpu_pct(before, after, wall),
        0,
    ))
}

pub(crate) fn run_baseline_and_lifecycle(
    url: &str,
    model_id: &str,
    iterations: usize,
) -> Result<BaselineAndLifecycleResult, String> {
    let direct_iters = (iterations / 2).max(15);
    let warmup = 2_usize;

    let rt = tokio::runtime::Runtime::new().map_err(|e| format!("rt: {e}"))?;
    let cfg = companion_core::EngineConfig {
        base_url: url.to_owned(),
        model_id: Some(model_id.to_owned()),
        ..Default::default()
    };
    let direct_client = DreadnoughtClient::new(cfg).map_err(|e| format!("client: {e}"))?;

    let direct_greedy = rt.block_on(run_direct_suite(
        &direct_client,
        model_id,
        "direct_greedy",
        false,
        warmup,
        direct_iters,
    ))?;
    let direct_matched = rt.block_on(run_direct_suite(
        &direct_client,
        model_id,
        "direct_matched_sampling",
        true,
        warmup,
        direct_iters,
    ))?;
    drop(rt);

    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let db_path = tmp.path().join("perf-baseline.db");
    let mut app_cfg = AppConfig::default();
    app_cfg.engine.base_url = url.to_owned();
    app_cfg.engine.model_id = Some(model_id.to_owned());
    app_cfg.storage.database_path = db_path.clone();
    app_cfg.typography.fonts_dir = tmp.path().join("fonts");
    app_cfg.library_dir = tmp.path().join("lib");

    let (app, mut bridge) = AppRuntime::start(app_cfg)?;
    let cmd_tx = bridge.cmd_tx.clone();
    let event_rx = bridge.event_rx.take().ok_or("missing event_rx")?;
    let router = app.block_on(async { UiEventRouter::spawn(event_rx) });
    let mut cid = app.block_on(router.wait_ready())?;
    let mut conv_rx = router.subscribe_conversation(cid);
    let mut new_conv_rx = router.subscribe_new_conversations();
    let perf = app.perf_recorder();

    for w in 0..warmup {
        let _ = app.block_on(execute_companion_turn(
            &cmd_tx,
            &mut conv_rx,
            cid,
            PROMPTS[w % 10],
        ))?;
        app.block_on(wait_slots_idle(url));
    }
    perf.clear();

    let before = sample_proc();
    let t0 = Instant::now();
    let mut samples = Vec::with_capacity(iterations);
    for i in 0..iterations {
        if i > 0 && i % 5 == 0 {
            app.block_on(cmd_tx.send(UiCommand::NewConversation))
                .map_err(|e| e.to_string())?;
            if let Ok(Some(next_cid)) = app.block_on(async {
                tokio::time::timeout(Duration::from_secs(15), new_conv_rx.recv()).await
            }) {
                cid = next_cid;
                conv_rx = router.subscribe_conversation(cid);
            }
        }
        let prompt = format!("Turn {i}: {}", PROMPTS[i % 10]);
        let s = app.block_on(execute_companion_turn(&cmd_tx, &mut conv_rx, cid, &prompt))?;
        if (i + 1) % 5 == 0 || i == 0 || i + 1 == iterations {
            let traces = perf.snapshot_traces();
            let last_t = traces.last();
            let pre_ms = last_t.map_or(0.0, |t| t.pre_inference_ns as f64 / 1_000_000.0);
            let pt = last_t.and_then(|t| t.prompt_tokens).unwrap_or(0);
            let rf = last_t.map_or(0, |t| t.recalled_facts);
            println!(
                "  [Baseline {}/{iterations}] dec={:.2}tok/s ttft={:.1}ms pre={:.2}ms pt={pt} facts={rf} tok={}",
                i + 1,
                s.decode_tok_s,
                s.ttft_ms,
                pre_ms,
                s.tokens
            );
        }
        samples.push(s);
        app.block_on(wait_slots_idle(url));
    }
    let wall = t0.elapsed();
    let after = sample_proc();
    let db_bytes = sqlite_bytes(&db_path);
    let traces = perf.snapshot_traces();
    let lifecycle_report = aggregate_traces(&traces);

    let companion_e2e = summarize_samples(
        "companion_e2e",
        warmup,
        &samples,
        wall,
        before.rss_kib,
        after.rss_kib,
        cpu_pct(before, after, wall),
        db_bytes,
    );
    router.abort();
    app.shutdown();

    let ret_greedy = if direct_greedy.decode_tok_s.mean > 0.0 {
        companion_e2e.decode_tok_s.mean / direct_greedy.decode_tok_s.mean * 100.0
    } else {
        0.0
    };
    let ret_matched = if direct_matched.decode_tok_s.mean > 0.0 {
        companion_e2e.decode_tok_s.mean / direct_matched.decode_tok_s.mean * 100.0
    } else {
        0.0
    };

    Ok(BaselineAndLifecycleResult {
        ttft_overhead_vs_greedy_ms: companion_e2e.ttft_ms.mean - direct_greedy.ttft_ms.mean,
        ttft_overhead_vs_matched_ms: companion_e2e.ttft_ms.mean - direct_matched.ttft_ms.mean,
        throughput_retention_vs_greedy_pct: ret_greedy,
        throughput_retention_vs_matched_pct: ret_matched,
        direct_greedy,
        direct_matched_sampling: direct_matched,
        companion_e2e,
        lifecycle_report,
    })
}
