# Design Spec: `crates/heartbeat` & `crates/progress`

## 1. `crates/heartbeat` — Centralized 1-Second Async Scheduler

### Responsibilities & Boundaries
- Single authoritative 1-second `tokio::time::interval(Duration::from_secs(1))` loop running on the background Tokio runtime (never on the GPUI thread).
- Configured with `MissedTickBehavior::Skip` so slow ticks never accumulate backlog bursts.
- Owns subscriber registry, non-overlapping execution guards, timeout enforcement, panic isolation, and live telemetry snapshot.

### Subscriber Model
```rust
#[async_trait]
pub trait HeartbeatSubscriber: Send + Sync {
    fn id(&self) -> &'static str;
    fn cadence(&self) -> Duration;
    fn timeout(&self) -> Duration;
    async fn on_tick(&self, ctx: HeartbeatContext) -> Result<(), SubscriberError>;
}
```

### Isolation Guarantees
1. **Non-Overlapping Guard:** Each subscriber has an `Arc<AtomicBool>` (`is_running`) checked via `compare_exchange(false, true, AcqRel, Acquire)` before dispatch. If a prior run is still active, the tick is skipped and `overlap_skips` increments.
2. **Panic & Error Isolation:** Each invocation runs inside `tokio::spawn(async move { ... })` wrapped with `tokio::time::timeout(subscriber.timeout(), ...)`. A panic terminates only that child `JoinHandle` (captured via `JoinError::is_panic()`), increments `panic_count`, logs via `tracing::error!`, and resets `is_running` via an RAII drop guard.
3. **Diagnostics Snapshot:** Publishes `HeartbeatDiagnostics` via `tokio::sync::watch::Sender`:
   - `tick_seq: u64`, `last_tick_at: DateTime<Utc>`
   - Per-subscriber `SubscriberStats`: `last_run_at`, `last_duration_ms`, `avg_duration_ms`, `run_count`, `error_count`, `timeout_count`, `panic_count`, `overlap_skip_count`, `last_error: Option<String>`.

### Registered Subscribers (Across Phases)
| Subscriber ID | Cadence | Timeout | Owner Crate |
|---|---|---|---|
| `storage_state_flush` | 5s | 2s | `persona` / `emotion` |
| `emotion_tick` | 1s | 250ms | `emotion` |
| `library_metadata_scan` | 10s | 5s | `library` |
| `memory_consolidation` | 300s | 30s | `memory` |
| `calendar_processor` | 300s (5m) | 10s | `calendar` |
| `beacon_evaluator` | 5s | 3s | `beacons` |
| `engine_health_probe` | 15s | 3s | `engine` |

---

## 2. `crates/progress` — Centralized Operation & Progress Tracking

### Responsibilities & Boundaries
- Authoritative registry for all long-running operations: engine connection/warmup, library ingestion, memory consolidation, persona switching/loading, bulk calendar/data operations.
- Emits lightweight reactive snapshots to `crates/ui` without locking the render loop.

### Domain Model
```rust
pub struct OperationRecord {
    pub id: OperationId,
    pub label: String,
    pub kind: OperationKind,
    pub state: OperationProgress, // Indeterminate | Determinate { completed: u64, total: u64 }
    pub started_at: Instant,
    pub status: OperationStatus,  // Running | Completed | Cancelled | Failed(String)
    pub cancellable: bool,
}
```

### Visibility Threshold & Lifecycle
1. Caller registers an operation via `ProgressService::start(label, kind, cancellable) -> OperationHandle` (returns an RAII guard + `CancellationToken`).
2. `OperationHandle` supports `.set_progress(completed, total)`, `.set_indeterminate(msg)`, `.complete()`, `.fail(err)`, and automatically marks cancelled/abandoned if dropped early without completion.
3. A lightweight monitor checks active `Running` operations every 100ms (or on registration): once any operation's `started_at.elapsed() >= config.visibility_threshold_ms` (default 500ms), `UiProgressState.should_show_window` becomes `true`.
4. `crates/ui` opens the dedicated GPUI **Progress Window** listing all active operations, determinate/indeterminate progress bars, elapsed `mm:ss.t` timers, and per-operation **Cancel** buttons.
5. When all operations complete or are cancelled, the progress window auto-closes. If any operation transitions to `Failed(err)`, the progress window closes and surfaces the exact error in the main application's error banner (and emits an Attention Beacon for background failures).
