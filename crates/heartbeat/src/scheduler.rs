//! 1-second heartbeat scheduler with non-overlapping guards, timeouts, and panic isolation.
//!
//! 1. Responsibility: Dispatches registered `HeartbeatSubscriber`s cleanly on a Tokio interval.
//! 2. Why it exists: Keeps periodic tasks synchronized, observable, and isolated from faults.
//! 3. Architectural boundaries: Background Tokio service; never touches GPUI main thread.
//! 4. Dependencies: `tokio`, `tokio-util`, `async-trait`, `chrono`, `tracing`.
//! 5. Relationships: Instantiated in `crates/app` and inspected by `crates/ui`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use crate::diagnostics::{HeartbeatDiagnostics, SubscriberStats};
use crate::error::SubscriberError;

/// Context passed into each subscriber invocation.
#[derive(Debug, Clone)]
pub struct HeartbeatContext {
    /// Current global tick sequence number.
    pub tick_seq: u64,
    /// UTC timestamp when the tick fired.
    pub now: DateTime<Utc>,
    /// Cancellation token linked to scheduler shutdown and per-run timeout.
    pub cancel: CancellationToken,
}

/// Trait implemented by any periodic background subsystem subscriber.
#[async_trait]
pub trait HeartbeatSubscriber: Send + Sync {
    /// Stable human-readable identifier (e.g., `"engine_health_probe"`).
    fn id(&self) -> &'static str;

    /// Desired interval between runs (rounded up to whole ticks, minimum 1 tick).
    fn cadence(&self) -> Duration;

    /// Maximum allowed runtime before cancellation/timeout telemetry triggers.
    fn timeout(&self) -> Duration;

    /// Executes one isolated tick cycle.
    async fn on_tick(&self, ctx: HeartbeatContext) -> Result<(), SubscriberError>;
}

struct RegisteredSubscriber {
    subscriber: Arc<dyn HeartbeatSubscriber>,
    in_flight: Arc<AtomicBool>,
    cadence_ticks: u64,
    next_due_tick: u64,
    stats: Arc<Mutex<SubscriberStats>>,
}

struct RunningGuard {
    flag: Arc<AtomicBool>,
    stats: Arc<Mutex<SubscriberStats>>,
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
        if let Ok(mut st) = self.stats.lock() {
            st.currently_running = false;
        }
    }
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Centralized 1-second heartbeat scheduler.
pub struct HeartbeatService {
    tick_period: Duration,
    subscribers: Arc<Mutex<Vec<RegisteredSubscriber>>>,
    latest_tick_seq: Arc<AtomicU64>,
    diag_tx: watch::Sender<HeartbeatDiagnostics>,
    diag_rx: watch::Receiver<HeartbeatDiagnostics>,
    cancel: CancellationToken,
}

impl HeartbeatService {
    /// Creates a new `HeartbeatService` with the standard 1-second tick period.
    #[must_use]
    pub fn new(cancel: CancellationToken) -> Self {
        Self::with_tick_period(Duration::from_secs(1), cancel)
    }

    /// Creates a `HeartbeatService` with an explicit tick period (useful for deterministic fast tests).
    #[must_use]
    pub fn with_tick_period(tick_period: Duration, cancel: CancellationToken) -> Self {
        let (diag_tx, diag_rx) = watch::channel(HeartbeatDiagnostics::default());
        Self {
            tick_period: tick_period.max(Duration::from_millis(10)),
            subscribers: Arc::new(Mutex::new(Vec::new())),
            latest_tick_seq: Arc::new(AtomicU64::new(0)),
            diag_tx,
            diag_rx,
            cancel,
        }
    }

    /// Registers a subscriber before or during execution.
    pub fn register(&self, subscriber: Arc<dyn HeartbeatSubscriber>) {
        let period_ms = u64::try_from(self.tick_period.as_millis())
            .unwrap_or(1000)
            .max(1);
        let sub_ms = u64::try_from(subscriber.cadence().as_millis()).unwrap_or(u64::MAX);
        let cadence_ticks = sub_ms.div_ceil(period_ms).max(1);
        let current_seq = self.latest_tick_seq.load(Ordering::Acquire);

        let stats = SubscriberStats {
            id: subscriber.id().to_owned(),
            cadence_ms: sub_ms,
            timeout_ms: u64::try_from(subscriber.timeout().as_millis()).unwrap_or(u64::MAX),
            currently_running: false,
            last_run_at: None,
            last_duration_ms: None,
            avg_duration_ms: 0.0,
            run_count: 0,
            error_count: 0,
            timeout_count: 0,
            panic_count: 0,
            overlap_skip_count: 0,
            last_error: None,
        };
        if let Ok(mut subs) = self.subscribers.lock() {
            subs.push(RegisteredSubscriber {
                subscriber,
                in_flight: Arc::new(AtomicBool::new(false)),
                cadence_ticks,
                next_due_tick: current_seq.saturating_add(1),
                stats: Arc::new(Mutex::new(stats)),
            });
        }
        publish_diagnostics(&self.diag_tx, current_seq, None, &self.subscribers);
    }

    /// Returns a live watch receiver for UI diagnostics.
    #[must_use]
    pub fn diagnostics(&self) -> watch::Receiver<HeartbeatDiagnostics> {
        self.diag_rx.clone()
    }

    /// Spawns the scheduler loop onto the current Tokio runtime and returns its handle.
    pub fn spawn(&self) -> tokio::task::JoinHandle<()> {
        let tick_period = self.tick_period;
        let subscribers = Arc::clone(&self.subscribers);
        let latest_tick_seq = Arc::clone(&self.latest_tick_seq);
        let diag_tx = self.diag_tx.clone();
        let cancel = self.cancel.clone();

        tokio::spawn(async move {
            let mut interval = tokio::time::interval(tick_period);
            interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
            let mut tick_seq: u64 = 0;
            let mut join_set = JoinSet::new();

            loop {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        tracing::info!("HeartbeatService shutting down cleanly");
                        break;
                    }
                    Some(_) = join_set.join_next(), if !join_set.is_empty() => {}
                    _ = interval.tick() => {
                        tick_seq = tick_seq.saturating_add(1);
                        latest_tick_seq.store(tick_seq, Ordering::Release);
                        let now_utc = Utc::now();
                        dispatch_tick(
                            tick_seq,
                            now_utc,
                            &subscribers,
                            &latest_tick_seq,
                            &diag_tx,
                            &cancel,
                            &mut join_set,
                        );
                    }
                }
            }

            let drain = tokio::time::timeout(Duration::from_secs(2), async {
                while join_set.join_next().await.is_some() {}
            })
            .await;
            if drain.is_err() {
                tracing::warn!(
                    "HeartbeatService shutdown drain timed out; aborting remaining tasks"
                );
                join_set.abort_all();
                while join_set.join_next().await.is_some() {}
            }
        })
    }
}

fn dispatch_tick(
    tick_seq: u64,
    now_utc: DateTime<Utc>,
    subscribers: &Arc<Mutex<Vec<RegisteredSubscriber>>>,
    latest_tick_seq: &Arc<AtomicU64>,
    diag_tx: &watch::Sender<HeartbeatDiagnostics>,
    cancel: &CancellationToken,
    join_set: &mut JoinSet<()>,
) {
    let mut to_spawn = Vec::new();
    if let Ok(mut subs) = subscribers.lock() {
        for entry in subs.iter_mut() {
            if tick_seq < entry.next_due_tick {
                continue;
            }

            if entry
                .in_flight
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                entry.next_due_tick = tick_seq.saturating_add(entry.cadence_ticks);
                if let Ok(mut st) = entry.stats.lock() {
                    st.overlap_skip_count = st.overlap_skip_count.saturating_add(1);
                }
                continue;
            }

            entry.next_due_tick = tick_seq.saturating_add(entry.cadence_ticks);
            if let Ok(mut st) = entry.stats.lock() {
                st.currently_running = true;
            }
            to_spawn.push((
                Arc::clone(&entry.subscriber),
                Arc::clone(&entry.in_flight),
                Arc::clone(&entry.stats),
            ));
        }
    }

    publish_diagnostics(diag_tx, tick_seq, Some(now_utc), subscribers);

    for (sub, in_flight, stats) in to_spawn {
        let subs_ref = Arc::clone(subscribers);
        let latest_ref = Arc::clone(latest_tick_seq);
        let diag_ref = diag_tx.clone();
        let run_cancel = cancel.child_token();
        let ctx = HeartbeatContext {
            tick_seq,
            now: now_utc,
            cancel: run_cancel.clone(),
        };
        join_set.spawn(async move {
            run_isolated_subscriber(sub, in_flight, stats, ctx, run_cancel).await;
            let cur_seq = latest_ref.load(Ordering::Acquire);
            publish_diagnostics(&diag_ref, cur_seq, Some(Utc::now()), &subs_ref);
        });
    }
}

async fn run_isolated_subscriber(
    sub: Arc<dyn HeartbeatSubscriber>,
    in_flight: Arc<AtomicBool>,
    stats: Arc<Mutex<SubscriberStats>>,
    ctx: HeartbeatContext,
    run_cancel: CancellationToken,
) {
    let _guard = RunningGuard {
        flag: in_flight,
        stats: Arc::clone(&stats),
    };
    let id = sub.id();
    let timeout_dur = sub.timeout().max(Duration::from_millis(10));
    let started = Instant::now();

    let handle = tokio::spawn(async move { sub.on_tick(ctx).await });
    let abort_guard = AbortOnDrop(handle.abort_handle());

    let outcome = tokio::time::timeout(timeout_dur, handle).await;
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    if let Ok(mut st) = stats.lock() {
        st.last_run_at = Some(Utc::now());
        st.last_duration_ms = Some(duration_ms);
        st.run_count = st.run_count.saturating_add(1);
        let n = st.run_count as f64;
        st.avg_duration_ms = if st.run_count == 1 {
            duration_ms as f64
        } else {
            ((st.avg_duration_ms * (n - 1.0)) + duration_ms as f64) / n
        };

        match outcome {
            Ok(Ok(Ok(()))) => {
                st.last_error = None;
            }
            Ok(Ok(Err(err))) => {
                st.error_count = st.error_count.saturating_add(1);
                st.last_error = Some(err.to_string());
                tracing::warn!(subscriber = id, error = %err, "Heartbeat subscriber error");
            }
            Ok(Err(join_err)) => {
                if join_err.is_panic() {
                    st.panic_count = st.panic_count.saturating_add(1);
                    st.last_error = Some(format!("subscriber panicked: {join_err}"));
                    tracing::error!(subscriber = id, error = %join_err, "Heartbeat subscriber panicked (isolated)");
                } else {
                    st.error_count = st.error_count.saturating_add(1);
                    st.last_error = Some(format!("task aborted: {join_err}"));
                }
            }
            Err(_) => {
                run_cancel.cancel();
                abort_guard.0.abort();
                st.timeout_count = st.timeout_count.saturating_add(1);
                st.last_error = Some(format!("timed out after {}ms", timeout_dur.as_millis()));
                tracing::warn!(
                    subscriber = id,
                    timeout_ms = timeout_dur.as_millis(),
                    "Heartbeat subscriber timed out"
                );
            }
        }
    } else if outcome.is_err() {
        run_cancel.cancel();
        abort_guard.0.abort();
    }
}

fn publish_diagnostics(
    diag_tx: &watch::Sender<HeartbeatDiagnostics>,
    tick_seq: u64,
    last_tick_at: Option<DateTime<Utc>>,
    subscribers: &Arc<Mutex<Vec<RegisteredSubscriber>>>,
) {
    if diag_tx.receiver_count() == 0 {
        return;
    }

    let list = subscribers
        .lock()
        .map(|subs| {
            subs.iter()
                .filter_map(|s| s.stats.lock().ok().map(|g| g.clone()))
                .collect()
        })
        .unwrap_or_default();

    diag_tx.send_if_modified(|diag| {
        let next_seq = tick_seq.max(diag.tick_seq);
        let next_ts = last_tick_at.or(diag.last_tick_at);
        *diag = HeartbeatDiagnostics {
            tick_seq: next_seq,
            last_tick_at: next_ts,
            subscribers: list,
        };
        true
    });
}
