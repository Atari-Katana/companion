#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! End-to-end throughput benchmark for Companion served by live Dreadnought (`infernix-serve`).
//!
//! 1. Responsibility: Measures Direct Dreadnought SSE, Companion Clean & Back-to-Back E2E, and Concurrent throughput.
//! 2. Why it exists: Quantifies real inference tokens/s, TTFT, ITL, and Companion runtime overhead.
//! 3. Architectural boundaries: Standalone benchmark binary under `crates/app/examples`; never touches UI thread.
//! 4. Dependencies: `companion`, `companion-{core,engine,ui}`, `tokio`, `chrono`, `serde_json`, `tempfile`.
//! 5. Relationships: Writes `docs/benchmarks/*.json` matching `docs/benchmarks/README.md` schema.

mod harness;

use std::process::ExitCode;
use std::time::Instant;

use companion::AppRuntime;
use companion_core::{AppConfig, EngineConfig, EngineHealthState};
use companion_engine::DreadnoughtClient;

use harness::{
    RunSample, SuiteStats, aggregate_samples, bench_entry, parse_args, run_companion_turn,
    run_direct_turn, switch_to_new_thread, wait_companion_ready, wait_slots_idle,
};

fn main() -> ExitCode {
    if let Err(err) = run_benchmark() {
        eprintln!("Benchmark failed: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run_benchmark() -> Result<(), String> {
    let (url, output_path) = parse_args()?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let client = DreadnoughtClient::new(EngineConfig {
        base_url: url.clone(),
        ..Default::default()
    })
    .map_err(|e| e.to_string())?;

    let (health, models) =
        rt.block_on(async { (client.health().await, client.list_models().await) });
    if health.state != EngineHealthState::Healthy {
        return Err(format!(
            "Dreadnought unhealthy at {url}: {:?}",
            health.error_summary
        ));
    }
    let model_id = models
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .map(|m| m.id)
        .ok_or_else(|| "Dreadnought returned no models".to_owned())?;
    println!(
        "Target: {url} | Model: {model_id} | Health RTT: {:?}ms",
        health.latency_ms
    );

    let _ = rt.block_on(run_direct_turn(
        &client,
        &model_id,
        "Write two sentences on Rust.",
        32,
    ))?;
    let mut records = Vec::new();
    let mut direct_128: Option<SuiteStats> = None;

    for max_tok in [64_u32, 128, 256] {
        let suite_start = Instant::now();
        let mut samples = Vec::new();
        for i in 0..3 {
            let prompt =
                format!("Turn {i}: Give a concise technical summary of lock-free ring buffers.");
            samples.push(rt.block_on(run_direct_turn(&client, &model_id, &prompt, max_tok))?);
        }
        let stats = aggregate_samples(&samples, suite_start.elapsed().as_secs_f64());
        println!(
            "[Direct max={max_tok}] decode={:.2} tok/s | e2e={:.2} tok/s | TTFT={:.1} ms | ITL p50={:.2}ms p95={:.2}ms | tokens={}",
            stats.decode_mean_tok_s,
            stats.e2e_mean_tok_s,
            stats.ttft_mean_ms,
            stats.itl_p50_ms,
            stats.itl_p95_ms,
            stats.total_tokens
        );
        records.push(bench_entry(
            "engine",
            &format!("direct_dreadnought_decode_tok_s_{max_tok}"),
            &format!("{model_id}, max_tokens={max_tok}, temp=0, 3 iters"),
            stats.decode_mean_tok_s,
            "tok/s",
        ));
        records.push(bench_entry(
            "engine",
            &format!("direct_dreadnought_ttft_ms_{max_tok}"),
            &format!("{model_id}, max_tokens={max_tok}, temp=0, 3 iters"),
            stats.ttft_mean_ms,
            "ms",
        ));
        if max_tok == 128 {
            direct_128 = Some(stats);
        }
    }

    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = url.clone();
    cfg.engine.model_id = Some(model_id.clone());
    cfg.storage.database_path = tmp.path().join("bench-companion.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");

    let (runtime, mut bridge) = AppRuntime::start(cfg)?;
    let cmd_tx = bridge.cmd_tx.clone();
    let mut event_rx = bridge.event_rx.take().ok_or("missing event_rx")?;
    let mut cid = rt.block_on(wait_companion_ready(&mut event_rx))?;
    let _ = rt.block_on(run_companion_turn(
        &cmd_tx,
        &mut event_rx,
        cid,
        "Reply in one short sentence.",
    ))?;
    rt.block_on(wait_slots_idle(&url));

    let clean_start = Instant::now();
    let mut clean_samples = Vec::new();
    for i in 0..6 {
        if i < 3 {
            cid = rt.block_on(switch_to_new_thread(&cmd_tx, &mut event_rx, cid))?;
        }
        let prompt = if i < 3 {
            format!("Thread {i}: Briefly explain zero-copy I/O in under 80 words.")
        } else {
            format!("Follow-up {i}: Briefly compare epoll and io_uring in under 80 words.")
        };
        let s = rt.block_on(run_companion_turn(&cmd_tx, &mut event_rx, cid, &prompt))?;
        println!(
            "  [Clean turn {i}] decode={:.2} tok/s | TTFT={:.1} ms | tokens={}",
            s.decode_tok_s, s.ttft_ms, s.tokens
        );
        clean_samples.push(s);
        rt.block_on(wait_slots_idle(&url));
    }
    let clean_stats = aggregate_samples(&clean_samples, clean_start.elapsed().as_secs_f64());

    let burst_start = Instant::now();
    let mut burst_samples = Vec::new();
    for i in 0..2 {
        let prompt = format!("Rapid turn {i}: Give two concise bullet points on WAL durability.");
        let s = rt.block_on(run_companion_turn(&cmd_tx, &mut event_rx, cid, &prompt))?;
        println!(
            "  [Rapid turn {i}] decode={:.2} tok/s | TTFT={:.1} ms | tokens={}",
            s.decode_tok_s, s.ttft_ms, s.tokens
        );
        burst_samples.push(s);
    }
    let burst_stats = aggregate_samples(&burst_samples, burst_start.elapsed().as_secs_f64());
    runtime.shutdown();
    rt.block_on(wait_slots_idle(&url));

    let (ttft_ovh, retain_pct) = direct_128.as_ref().map_or((0.0, 100.0), |d| {
        (
            clean_stats.ttft_mean_ms - d.ttft_mean_ms,
            (clean_stats.decode_mean_tok_s / d.decode_mean_tok_s.max(1e-6)) * 100.0,
        )
    });
    println!(
        "[Companion Clean E2E (6 turns)] decode={:.2} tok/s ({retain_pct:.1}% of direct) | e2e={:.2} tok/s | TTFT={:.1} ms ({ttft_ovh:+.1} ms overhead) | ITL p50={:.2}ms p95={:.2}ms | tokens={}",
        clean_stats.decode_mean_tok_s,
        clean_stats.e2e_mean_tok_s,
        clean_stats.ttft_mean_ms,
        clean_stats.itl_p50_ms,
        clean_stats.itl_p95_ms,
        clean_stats.total_tokens
    );
    println!(
        "[Companion Back-to-Back (2 turns w/ post-turn overlap)] decode={:.2} tok/s | e2e={:.2} tok/s | TTFT={:.1} ms | tokens={}",
        burst_stats.decode_mean_tok_s,
        burst_stats.e2e_mean_tok_s,
        burst_stats.ttft_mean_ms,
        burst_stats.total_tokens
    );
    records.push(bench_entry(
        "engine",
        "companion_clean_e2e_decode_tok_s",
        &format!("{model_id} via AppRuntime+SQLite+Engram+UiBridge, 6 clean turns"),
        clean_stats.decode_mean_tok_s,
        "tok/s",
    ));
    records.push(bench_entry(
        "engine",
        "companion_clean_e2e_ttft_ms",
        &format!("{model_id} via AppRuntime+SQLite+Engram+UiBridge, 6 clean turns"),
        clean_stats.ttft_mean_ms,
        "ms",
    ));
    records.push(bench_entry(
        "engine",
        "companion_clean_e2e_overhead_ms",
        "Companion Clean TTFT minus Direct Dreadnought (128 tok) TTFT",
        ttft_ovh,
        "ms",
    ));
    records.push(bench_entry(
        "engine",
        "companion_rapid_overlap_decode_tok_s",
        &format!("{model_id} back-to-back turns with background extraction overlap"),
        burst_stats.decode_mean_tok_s,
        "tok/s",
    ));

    for conc in [2_usize, 4] {
        let wall_start = Instant::now();
        let samples = rt.block_on(async {
            let mut handles = Vec::new();
            for i in 0..conc {
                let (c, m) = (client.clone(), model_id.clone());
                handles.push(tokio::spawn(async move {
                    let p = format!(
                        "Stream {i}: Summarize SQLite WAL durability guarantees concisely."
                    );
                    run_direct_turn(&c, &m, &p, 128).await
                }));
            }
            let mut out = Vec::with_capacity(conc);
            for h in handles {
                out.push(h.await.map_err(|e| e.to_string())??);
            }
            Ok::<Vec<RunSample>, String>(out)
        })?;
        let wall_s = wall_start.elapsed().as_secs_f64().max(1e-6);
        let stats = aggregate_samples(&samples, wall_s);
        let agg = stats.total_tokens as f64 / stats.total_wall_s;
        println!(
            "[Concurrent N={conc} max=128] aggregate={agg:.2} tok/s | mean_ttft={:.1} ms | total_tokens={} | wall={wall_s:.2}s",
            stats.ttft_mean_ms, stats.total_tokens
        );
        records.push(bench_entry(
            "engine",
            &format!("concurrent_aggregate_tok_s_{conc}"),
            &format!("{model_id}, concurrency={conc}, max_tokens=128"),
            agg,
            "tok/s",
        ));
    }

    if let Some(path) = output_path {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let payload = serde_json::to_string_pretty(&records).map_err(|e| e.to_string())?;
        std::fs::write(&path, payload).map_err(|e| e.to_string())?;
        println!("Wrote benchmark record to {}", path.display());
    }
    Ok(())
}
