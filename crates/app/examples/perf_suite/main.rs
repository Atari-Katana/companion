#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Unified permanent benchmark suite for Companion across baseline, 17-stage lifecycle, memory scale, concurrency, and long sessions.

mod metrics;
mod workloads_baseline;
mod workloads_concurrency;
mod workloads_long_session;
mod workloads_memory;

use std::path::{Path, PathBuf};

use chrono::Utc;
use companion_core::EngineConfig;
use companion_engine::DreadnoughtClient;
use serde::Serialize;

use crate::metrics::env_metadata;
use crate::workloads_baseline::{BaselineAndLifecycleResult, run_baseline_and_lifecycle};
use crate::workloads_concurrency::{ConcurrencyWorkloadReport, run_concurrency_suite};
use crate::workloads_long_session::{LongSessionReport, run_long_session};
use crate::workloads_memory::{MemoryWorkloadReport, run_memory_tiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Baseline,
    Lifecycle,
    Memory,
    Concurrency,
    LongSession,
    Microbench,
    Full,
}

#[derive(Debug, Serialize)]
struct PerfSuiteArtifact {
    timestamp: String,
    tag: String,
    mode: String,
    environment: serde_json::Value,
    baseline_and_lifecycle: Option<BaselineAndLifecycleResult>,
    memory: Option<MemoryWorkloadReport>,
    concurrency: Option<ConcurrencyWorkloadReport>,
    long_session: Option<LongSessionReport>,
}

struct Cli {
    mode: Mode,
    url: String,
    iterations: usize,
    output_dir: PathBuf,
    fixtures_dir: PathBuf,
    tag: String,
    memory_tiers: Vec<usize>,
    long_turns: usize,
}

fn parse_cli() -> Result<Cli, String> {
    let mut args = std::env::args().skip(1);
    let mode_str = args
        .next()
        .ok_or("usage: perf_suite <baseline|lifecycle|memory|concurrency|long-session|microbench|full> [flags]")?;
    let mode = match mode_str.as_str() {
        "baseline" => Mode::Baseline,
        "lifecycle" => Mode::Lifecycle,
        "memory" => Mode::Memory,
        "concurrency" => Mode::Concurrency,
        "long-session" => Mode::LongSession,
        "microbench" => Mode::Microbench,
        "full" => Mode::Full,
        other => return Err(format!("unknown mode '{other}'")),
    };
    let mut cli = Cli {
        mode,
        url: std::env::var("DREADNOUGHT_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:1337".to_owned()),
        iterations: 30,
        output_dir: PathBuf::from("docs/benchmarks"),
        fixtures_dir: PathBuf::from("/tmp/companion_perf_fixtures"),
        tag: "run".to_owned(),
        memory_tiers: vec![0, 1000, 10_000, 50_000, 100_000],
        long_turns: 500,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--url" => cli.url = args.next().ok_or("--url requires value")?,
            "--iterations" => {
                cli.iterations = args
                    .next()
                    .ok_or("--iterations requires integer")?
                    .parse::<usize>()
                    .map_err(|e| e.to_string())?
                    .max(1);
            }
            "--output-dir" => {
                cli.output_dir = PathBuf::from(args.next().ok_or("--output-dir requires path")?)
            }
            "--fixtures-dir" => {
                cli.fixtures_dir = PathBuf::from(args.next().ok_or("--fixtures-dir requires path")?)
            }
            "--tag" => cli.tag = args.next().ok_or("--tag requires string")?,
            "--memory-tiers" => {
                let raw = args.next().ok_or("--memory-tiers requires comma list")?;
                cli.memory_tiers = raw
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(|s| s.trim().parse::<usize>().map_err(|e| e.to_string()))
                    .collect::<Result<Vec<_>, _>>()?;
            }
            "--long-turns" => {
                cli.long_turns = args
                    .next()
                    .ok_or("--long-turns requires integer")?
                    .parse::<usize>()
                    .map_err(|e| e.to_string())?;
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
    }
    Ok(cli)
}

fn discover_model(url: &str) -> Result<String, String> {
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let cfg = EngineConfig {
        base_url: url.to_owned(),
        ..Default::default()
    };
    let client = DreadnoughtClient::new(cfg).map_err(|e| e.to_string())?;
    let health = rt.block_on(client.health());
    let models = rt
        .block_on(client.list_models())
        .map_err(|e| e.to_string())?;
    let model = models
        .first()
        .map(|m| m.id.clone())
        .ok_or("no models reported")?;
    println!(
        "Target: {url} | Model: {model} | RTT: {:?}ms",
        health.latency_ms
    );
    Ok(model)
}

fn run_criterion_microbenches() -> Result<(), String> {
    let specs = [
        ("companion-engine", "stream_bench"),
        ("companion-storage", "sqlite_bench"),
        ("companion-memory", "vector_bench"),
        ("companion-context", "context_bench"),
        ("companion-emotion", "emotion_bench"),
        ("companion-calendar", "calendar_bench"),
        ("companion-signals", "signals_bench"),
        ("companion-heartbeat", "heartbeat_bench"),
        ("companion-library", "library_bench"),
        ("companion-agents", "agents_bench"),
    ];
    for (pkg, bench) in specs {
        let status = std::process::Command::new("cargo")
            .args([
                "bench",
                "-p",
                pkg,
                "--bench",
                bench,
                "--",
                "--sample-size",
                "20",
                "--warm-up-time",
                "1",
                "--measurement-time",
                "2",
            ])
            .status()
            .map_err(|e| format!("failed to spawn cargo bench: {e}"))?;
        if !status.success() {
            return Err(format!("microbench {pkg}::{bench} exited with {status}"));
        }
    }
    Ok(())
}

fn write_artifact(
    dir: &Path,
    tag: &str,
    mode_name: &str,
    artifact: &PerfSuiteArtifact,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("20261216-{tag}-{mode_name}.json"));
    let json = serde_json::to_string_pretty(artifact).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| e.to_string())?;
    println!("Wrote {}", path.display());
    Ok(())
}

fn main() {
    let cli = match parse_cli() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };

    if cli.mode == Mode::Microbench {
        if let Err(e) = run_criterion_microbenches() {
            eprintln!("microbench error: {e}");
            std::process::exit(1);
        }
        return;
    }

    let model = match discover_model(&cli.url) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("endpoint error: {e}");
            std::process::exit(1);
        }
    };

    let want_base = matches!(cli.mode, Mode::Baseline | Mode::Lifecycle | Mode::Full);
    let want_mem = matches!(cli.mode, Mode::Memory | Mode::Full);
    let want_conc = matches!(cli.mode, Mode::Concurrency | Mode::Full);
    let want_long = matches!(cli.mode, Mode::LongSession | Mode::Full);

    let baseline_and_lifecycle = if want_base {
        Some(
            run_baseline_and_lifecycle(&cli.url, &model, cli.iterations)
                .expect("baseline/lifecycle failed"),
        )
    } else {
        None
    };
    let memory = if want_mem {
        Some(
            run_memory_tiers(&cli.url, &model, &cli.fixtures_dir, &cli.memory_tiers)
                .expect("memory workload failed"),
        )
    } else {
        None
    };
    let concurrency = if want_conc {
        Some(run_concurrency_suite(&cli.url, &model, &[1, 2, 4, 8]).expect("concurrency failed"))
    } else {
        None
    };
    let long_session = if want_long {
        let cps: Vec<usize> = [10, 50, 100, 250, 500]
            .into_iter()
            .filter(|&c| c <= cli.long_turns)
            .collect();
        Some(run_long_session(&cli.url, &model, cli.long_turns, &cps).expect("long-session failed"))
    } else {
        None
    };

    if cli.mode == Mode::Full
        && let Err(e) = run_criterion_microbenches()
    {
        eprintln!("warning: criterion suite reported: {e}");
    }

    let mode_label = match cli.mode {
        Mode::Baseline => "baseline",
        Mode::Lifecycle => "lifecycle",
        Mode::Memory => "memory",
        Mode::Concurrency => "concurrency",
        Mode::LongSession => "long-session",
        Mode::Microbench => "microbench",
        Mode::Full => "full",
    };

    if let Some(ref bl) = baseline_and_lifecycle {
        println!(
            "Summary [{}]: DirectGreedy={:.2} tok/s ({:.1}ms TTFT) | DirectMatched={:.2} tok/s ({:.1}ms TTFT) | Companion={:.2} tok/s ({:.1}ms TTFT, E2E {:.2} tok/s) | RetGreedy={:.1}% | RetMatched={:.1}%",
            cli.tag,
            bl.direct_greedy.decode_tok_s.mean,
            bl.direct_greedy.ttft_ms.mean,
            bl.direct_matched_sampling.decode_tok_s.mean,
            bl.direct_matched_sampling.ttft_ms.mean,
            bl.companion_e2e.decode_tok_s.mean,
            bl.companion_e2e.ttft_ms.mean,
            bl.companion_e2e.e2e_tok_s.mean,
            bl.throughput_retention_vs_greedy_pct,
            bl.throughput_retention_vs_matched_pct,
        );
    }

    let artifact = PerfSuiteArtifact {
        timestamp: Utc::now().to_rfc3339(),
        tag: cli.tag.clone(),
        mode: mode_label.to_owned(),
        environment: env_metadata(&cli.url),
        baseline_and_lifecycle,
        memory,
        concurrency,
        long_session,
    };
    write_artifact(&cli.output_dir, &cli.tag, mode_label, &artifact).expect("write artifact");
}
