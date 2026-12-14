//! Measurement structs, SSE drivers, and Companion turn harnesses for `throughput_bench`.
//!
//! 1. Responsibility: Executes Direct Dreadnought SSE, Companion E2E turns, and idle checks.
//! 2. Why it exists: Keeps `examples/throughput_bench` modular and comfortably under 500 lines.
//! 3. Architectural boundaries: Benchmark harness helper module; no UI dependencies.
//! 4. Dependencies: `companion-{core,engine,ui}`, `tokio`, `tokio-util`, `chrono`, `serde_json`.
//! 5. Relationships: Imported by `crates/app/examples/throughput_bench/main.rs`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::Utc;
use companion_core::{ConversationId, EngineHealthState};
use companion_engine::{ChatPromptMessage, ChatRequest, DreadnoughtClient, StreamEvent};
use companion_ui::{UiCommand, UiEvent};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const HARDWARE_LABEL: &str = "Ryzen 9 5900X / 32GB / RTX 5060 Ti / Linux";

#[derive(Clone, Debug)]
pub(crate) struct RunSample {
    pub(crate) ttft_ms: f64,
    pub(crate) decode_tok_s: f64,
    pub(crate) e2e_tok_s: f64,
    pub(crate) itl_ms: Vec<f64>,
    pub(crate) tokens: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct SuiteStats {
    pub(crate) ttft_mean_ms: f64,
    pub(crate) decode_mean_tok_s: f64,
    pub(crate) e2e_mean_tok_s: f64,
    pub(crate) itl_p50_ms: f64,
    pub(crate) itl_p95_ms: f64,
    pub(crate) total_tokens: u64,
    pub(crate) total_wall_s: f64,
}

pub(crate) fn parse_args() -> Result<(String, Option<PathBuf>), String> {
    let mut args = std::env::args().skip(1);
    let mut url =
        std::env::var("DREADNOUGHT_URL").unwrap_or_else(|_| "http://127.0.0.1:1337".to_owned());
    let mut output = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--url" => {
                url = args
                    .next()
                    .ok_or_else(|| "--url requires a URL".to_owned())?
            }
            "--output" => {
                output = Some(PathBuf::from(
                    args.next()
                        .ok_or_else(|| "--output requires a path".to_owned())?,
                ));
            }
            "--help" | "-h" => {
                println!("throughput_bench [--url URL] [--output JSON_PATH]");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument '{other}'")),
        }
    }
    Ok((url, output))
}

fn percentile(sorted: &[f64], pct: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

pub(crate) fn aggregate_samples(samples: &[RunSample], wall_s: f64) -> SuiteStats {
    let n = samples.len().max(1) as f64;
    let mut all_itl: Vec<f64> = samples
        .iter()
        .flat_map(|s| s.itl_ms.iter().copied())
        .collect();
    all_itl.sort_by(f64::total_cmp);
    SuiteStats {
        ttft_mean_ms: samples.iter().map(|s| s.ttft_ms).sum::<f64>() / n,
        decode_mean_tok_s: samples.iter().map(|s| s.decode_tok_s).sum::<f64>() / n,
        e2e_mean_tok_s: samples.iter().map(|s| s.e2e_tok_s).sum::<f64>() / n,
        itl_p50_ms: percentile(&all_itl, 0.50),
        itl_p95_ms: percentile(&all_itl, 0.95),
        total_tokens: samples.iter().map(|s| u64::from(s.tokens)).sum(),
        total_wall_s: wall_s,
    }
}

fn build_sample(
    start: Instant,
    first: Option<Instant>,
    itl_ms: Vec<f64>,
    tokens: u32,
) -> RunSample {
    let total_s = start.elapsed().as_secs_f64().max(1e-6);
    let ttft_s = first
        .map_or(total_s, |t| t.duration_since(start).as_secs_f64())
        .max(1e-6);
    let decode_s = (total_s - ttft_s).max(1e-4);
    RunSample {
        ttft_ms: ttft_s * 1000.0,
        decode_tok_s: f64::from(tokens.saturating_sub(1).max(1)) / decode_s,
        e2e_tok_s: f64::from(tokens) / total_s,
        itl_ms,
        tokens,
    }
}

pub(crate) async fn run_direct_turn(
    client: &DreadnoughtClient,
    model_id: &str,
    prompt: &str,
    max_tokens: u32,
) -> Result<RunSample, String> {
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
    req.max_completion_tokens = Some(max_tokens);
    req.temperature = Some(0.0);
    req.seed = Some(42);

    let start = Instant::now();
    let mut rx = client
        .chat_stream(req, CancellationToken::new())
        .await
        .map_err(|e| format!("chat_stream failed: {e}"))?;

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
            StreamEvent::Finished { .. } | StreamEvent::Cancelled => break,
        }
    }
    Ok(build_sample(
        start,
        first,
        itl_ms,
        usage_tok.unwrap_or(chunks).max(1),
    ))
}

pub(crate) async fn wait_slots_idle(base_url: &str) {
    tokio::time::sleep(Duration::from_millis(350)).await;
    let host_port = base_url
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or("127.0.0.1:1337");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut idle_streak = 0_u8;
    while tokio::time::Instant::now() < deadline {
        let mut is_idle = false;
        if let Ok(mut stream) = TcpStream::connect(host_port).await {
            let req =
                format!("GET /monitor HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
            if stream.write_all(req.as_bytes()).await.is_ok() {
                let mut buf = String::new();
                if stream.read_to_string(&mut buf).await.is_ok()
                    && let Some((_, body)) = buf.split_once("\r\n\r\n")
                    && let Ok(val) = serde_json::from_str::<Value>(body)
                    && val["active"].as_array().is_some_and(Vec::is_empty)
                {
                    is_idle = true;
                }
            }
        }
        if is_idle {
            idle_streak += 1;
            if idle_streak >= 2 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        } else {
            idle_streak = 0;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

pub(crate) async fn wait_companion_ready(
    event_rx: &mut mpsc::Receiver<UiEvent>,
) -> Result<ConversationId, String> {
    let (mut cid, mut healthy) = (None, false);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::time::Instant::now() < deadline && (cid.is_none() || !healthy) {
        if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(1), event_rx.recv()).await {
            match ev {
                UiEvent::Hydrated {
                    active_conversation,
                    ..
                } => cid = Some(active_conversation),
                UiEvent::EngineStatus {
                    state: EngineHealthState::Healthy,
                    ..
                } => healthy = true,
                _ => {}
            }
        }
    }
    if !healthy {
        return Err("Companion did not observe healthy Dreadnought status".to_owned());
    }
    cid.ok_or_else(|| "Companion did not hydrate initial conversation".to_owned())
}

pub(crate) async fn run_companion_turn(
    cmd_tx: &mpsc::Sender<UiCommand>,
    event_rx: &mut mpsc::Receiver<UiEvent>,
    cid: ConversationId,
    prompt: &str,
) -> Result<RunSample, String> {
    let start = Instant::now();
    cmd_tx
        .send(UiCommand::SendMessage {
            conversation_id: cid,
            text: prompt.to_owned(),
        })
        .await
        .map_err(|e| format!("send cmd failed: {e}"))?;

    let (mut first, mut last, mut itl_ms, mut chunks, mut tok) =
        (None, None, Vec::new(), 0_u32, None);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    while tokio::time::Instant::now() < deadline {
        let ev = tokio::time::timeout(Duration::from_secs(45), event_rx.recv())
            .await
            .map_err(|_| "timeout waiting for UiEvent".to_owned())?
            .ok_or_else(|| "event channel closed".to_owned())?;
        match ev {
            UiEvent::StreamContentDelta { .. } | UiEvent::StreamReasoningDelta { .. } => {
                let now = Instant::now();
                if first.is_none() {
                    first = Some(now);
                } else if let Some(prev) = last {
                    itl_ms.push(now.duration_since(prev).as_secs_f64() * 1000.0);
                }
                last = Some(now);
                chunks += 1;
            }
            UiEvent::StreamFinished { token_count, .. } => {
                tok = token_count;
                break;
            }
            UiEvent::StreamError { error, .. } => return Err(format!("StreamError: {error}")),
            _ => {}
        }
    }
    if tok.is_none() && chunks == 0 {
        return Err("companion turn timed out without tokens".to_owned());
    }
    Ok(build_sample(
        start,
        first,
        itl_ms,
        tok.unwrap_or(chunks).max(1),
    ))
}

pub(crate) async fn switch_to_new_thread(
    cmd_tx: &mpsc::Sender<UiCommand>,
    event_rx: &mut mpsc::Receiver<UiEvent>,
    prev_cid: ConversationId,
) -> Result<ConversationId, String> {
    cmd_tx
        .send(UiCommand::NewConversation)
        .await
        .map_err(|e| e.to_string())?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(UiEvent::Hydrated {
            active_conversation,
            ..
        })) = tokio::time::timeout(Duration::from_millis(500), event_rx.recv()).await
            && active_conversation != prev_cid
        {
            return Ok(active_conversation);
        }
    }
    Err("timed out waiting for NewConversation hydration".to_owned())
}

pub(crate) fn bench_entry(sub: &str, name: &str, cond: &str, value: f64, unit: &str) -> Value {
    json!({
        "timestamp": Utc::now().to_rfc3339(),
        "git_commit": "companion-live-bench",
        "subsystem": sub,
        "benchmark_name": name,
        "hardware": HARDWARE_LABEL,
        "conditions": cond,
        "measurement": { "value": (value * 100.0).round() / 100.0, "unit": unit },
        "previous_measurement": null,
        "pct_change": null,
        "status": "baseline"
    })
}
