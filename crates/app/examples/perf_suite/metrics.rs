//! Shared statistics, process telemetry, SQLite sizing, and concurrent UI event router for `perf_suite`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use companion_core::{ConversationId, EngineHealthState};
use companion_ui::UiEvent;
use serde::Serialize;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc};

/// Distribution summary across measured samples.
#[derive(Debug, Clone, Serialize, Default)]
pub(crate) struct DistStats {
    pub count: usize,
    pub mean: f64,
    pub median: f64,
    pub stddev: f64,
    pub min: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

/// Computes `DistStats` for a slice of finite values.
pub(crate) fn calc_stats(vals: &[f64]) -> DistStats {
    if vals.is_empty() {
        return DistStats::default();
    }
    let mut sorted = vals.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len() as f64;
    let mean = sorted.iter().sum::<f64>() / n;
    let var = sorted.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
    DistStats {
        count: sorted.len(),
        mean,
        median: pct_sorted(&sorted, 50.0),
        stddev: var.sqrt(),
        min: sorted[0],
        p95: pct_sorted(&sorted, 95.0),
        p99: pct_sorted(&sorted, 99.0),
        max: *sorted.last().unwrap_or(&0.0),
    }
}

pub(crate) fn pct_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * (p / 100.0)).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

/// Process resource snapshot read from Linux `/proc/self/{status,stat}`.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ProcSample {
    pub rss_kib: u64,
    pub hwm_kib: u64,
    pub cpu_ticks: u64,
}

pub(crate) fn sample_proc() -> ProcSample {
    let mut out = ProcSample::default();
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                out.rss_kib = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
            } else if let Some(rest) = line.strip_prefix("VmHWM:") {
                out.hwm_kib = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
            }
        }
    }
    if let Ok(stat) = std::fs::read_to_string("/proc/self/stat")
        && let Some(rparen) = stat.rfind(')')
    {
        let fields: Vec<&str> = stat[rparen + 2..].split_whitespace().collect();
        // Fields 11 (utime) and 12 (stime) after state (index 0 in tail = field 3).
        let utime = fields
            .get(11)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let stime = fields
            .get(12)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        out.cpu_ticks = utime.saturating_add(stime);
    }
    out
}

/// Converts delta CPU ticks across `wall` duration into `%CPU` (100% = 1 core).
pub(crate) fn cpu_pct(before: ProcSample, after: ProcSample, wall: Duration) -> Option<f64> {
    let secs = wall.as_secs_f64();
    if secs <= 0.0 {
        return None;
    }
    let dticks = after.cpu_ticks.saturating_sub(before.cpu_ticks) as f64;
    // Linux USER_HZ is 100 Hz on x86_64.
    Some((dticks / 100.0) / secs * 100.0)
}

/// Total SQLite main + WAL + SHM bytes on disk.
pub(crate) fn sqlite_bytes(db_path: &Path) -> u64 {
    let main = std::fs::metadata(db_path).map_or(0, |m| m.len());
    let wal = std::fs::metadata(format!("{}-wal", db_path.display())).map_or(0, |m| m.len());
    let shm = std::fs::metadata(format!("{}-shm", db_path.display())).map_or(0, |m| m.len());
    main.saturating_add(wal).saturating_add(shm)
}

/// Terminal event delivered by `UiEventRouter` for one conversation turn.
#[derive(Debug, Clone)]
pub(crate) enum RoutedTurnEvent {
    Delta(Instant),
    Finished { token_count: Option<u32> },
    Cancelled,
    Error { error: String },
}

/// Non-blocking multi-conversation `UiEvent` router keeping `event_tx` drained.
pub(crate) struct UiEventRouter {
    per_conv: Arc<Mutex<HashMap<ConversationId, mpsc::UnboundedSender<RoutedTurnEvent>>>>,
    boot: Arc<Mutex<BootState>>,
    boot_notify: Arc<Notify>,
    new_conv: Arc<Mutex<Option<mpsc::UnboundedSender<ConversationId>>>>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct BootState {
    hydrated_conv: Option<ConversationId>,
    healthy: bool,
}

impl UiEventRouter {
    pub(crate) fn spawn(mut rx: mpsc::Receiver<UiEvent>) -> Self {
        let per_conv: Arc<Mutex<HashMap<ConversationId, mpsc::UnboundedSender<RoutedTurnEvent>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let boot = Arc::new(Mutex::new(BootState::default()));
        let boot_notify = Arc::new(Notify::new());
        let new_conv: Arc<Mutex<Option<mpsc::UnboundedSender<ConversationId>>>> =
            Arc::new(Mutex::new(None));

        let pc = Arc::clone(&per_conv);
        let bt = Arc::clone(&boot);
        let bn = Arc::clone(&boot_notify);
        let nc = Arc::clone(&new_conv);

        let task = tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    UiEvent::Hydrated {
                        active_conversation,
                        ..
                    } => {
                        if let Ok(mut b) = bt.lock() {
                            b.hydrated_conv = Some(active_conversation);
                        }
                        bn.notify_waiters();
                        if let Ok(guard) = nc.lock()
                            && let Some(tx) = guard.as_ref()
                        {
                            let _ = tx.send(active_conversation);
                        }
                    }
                    UiEvent::EngineStatus {
                        state: EngineHealthState::Healthy,
                        ..
                    } => {
                        if let Ok(mut b) = bt.lock() {
                            b.healthy = true;
                        }
                        bn.notify_waiters();
                    }
                    UiEvent::StreamContentDelta {
                        conversation_id, ..
                    }
                    | UiEvent::StreamReasoningDelta {
                        conversation_id, ..
                    } => {
                        let now = Instant::now();
                        if let Ok(guard) = pc.lock()
                            && let Some(tx) = guard.get(&conversation_id)
                        {
                            let _ = tx.send(RoutedTurnEvent::Delta(now));
                        }
                    }
                    UiEvent::StreamFinished {
                        conversation_id,
                        token_count,
                        ..
                    } => {
                        if let Ok(guard) = pc.lock()
                            && let Some(tx) = guard.get(&conversation_id)
                        {
                            let _ = tx.send(RoutedTurnEvent::Finished { token_count });
                        }
                    }
                    UiEvent::StreamCancelled {
                        conversation_id, ..
                    } => {
                        if let Ok(guard) = pc.lock()
                            && let Some(tx) = guard.get(&conversation_id)
                        {
                            let _ = tx.send(RoutedTurnEvent::Cancelled);
                        }
                    }
                    UiEvent::StreamError {
                        conversation_id: Some(conversation_id),
                        error,
                        ..
                    } => {
                        if let Ok(guard) = pc.lock()
                            && let Some(tx) = guard.get(&conversation_id)
                        {
                            let _ = tx.send(RoutedTurnEvent::Error { error });
                        }
                    }
                    _ => {}
                }
            }
        });

        Self {
            per_conv,
            boot,
            boot_notify,
            new_conv,
            task,
        }
    }

    pub(crate) async fn wait_ready(&self) -> Result<ConversationId, String> {
        let dl = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let notified = self.boot_notify.notified();
            if let Ok(b) = self.boot.lock()
                && let (Some(cid), true) = (b.hydrated_conv, b.healthy)
            {
                return Ok(cid);
            }
            if tokio::time::Instant::now() >= dl {
                return Err("timed out waiting for Companion boot/health".to_owned());
            }
            let _ = tokio::time::timeout(Duration::from_millis(200), notified).await;
        }
    }

    pub(crate) fn subscribe_conversation(
        &self,
        cid: ConversationId,
    ) -> mpsc::UnboundedReceiver<RoutedTurnEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        if let Ok(mut guard) = self.per_conv.lock() {
            guard.insert(cid, tx);
        }
        rx
    }

    pub(crate) fn subscribe_new_conversations(&self) -> mpsc::UnboundedReceiver<ConversationId> {
        let (tx, rx) = mpsc::unbounded_channel();
        if let Ok(mut guard) = self.new_conv.lock() {
            *guard = Some(tx);
        }
        rx
    }

    pub(crate) fn abort(self) {
        self.task.abort();
    }
}

/// Polls Dreadnought `/monitor` until all slots report idle so post-turn jobs don't bias next run.
pub(crate) async fn wait_slots_idle(url: &str) {
    tokio::time::sleep(Duration::from_millis(350)).await;
    let host_port = url
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or("127.0.0.1:1337")
        .to_owned();
    let dl = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut streak = 0u32;
    while tokio::time::Instant::now() < dl {
        if let Ok(mut stream) = TcpStream::connect(&host_port).await {
            let req =
                format!("GET /monitor HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
            if stream.write_all(req.as_bytes()).await.is_ok() {
                let mut raw = Vec::new();
                if stream.read_to_end(&mut raw).await.is_ok() {
                    let s = String::from_utf8_lossy(&raw);
                    if let Some((_, body)) = s.split_once("\r\n\r\n")
                        && !body.contains("\"busy\":true")
                        && !body.contains("ACTIVE_GENERATION")
                        && !body.contains("ACTIVE_PREFILL")
                    {
                        streak += 1;
                        if streak >= 3 {
                            return;
                        }
                    } else {
                        streak = 0;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

pub(crate) fn env_metadata(url: &str) -> serde_json::Value {
    let git_commit = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|| "unknown".to_owned());
    let rustc = std::process::Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|| "unknown".to_owned());
    json!({
        "git_commit": git_commit,
        "rustc": rustc,
        "url": url,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cpus": std::thread::available_parallelism().map_or(1, |n| n.get()),
    })
}
