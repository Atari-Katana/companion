# Wave 1 Proposal & Implementation Contract: Core, Heartbeat & Progress (`ISS-006`..`ISS-008`)

## 1. Issue IDs & Metadata
| ID | Wave | Sev | Priority | Confidence | Subsystem |
|---|---|---|---|---|---|
| `ISS-006` | W1 | HIGH | P1 | CONFIRMED | `core` |
| `ISS-007` | W1 | HIGH | P1 | CONFIRMED | `heartbeat` / `app` |
| `ISS-008` | W1 | HIGH | P1 | CONFIRMED | `progress` |

Companion proposal: [wave1-storage-persona-emotion.md](file:///home/davidjackson/companion/engineering/proposals/wave1-storage-persona-emotion.md).
Pre-fix reproduction log: [wave1.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave1.md).

## 2. Executive Summary & Scope
Fixes configuration path hardening (`companion-core`), deterministic tick scheduling, atomic monotonic diagnostics, and graceful task-drained shutdown (`companion-heartbeat` + `crates/app`), and cancellation/hysteresis/20Hz-noise defects (`companion-progress`).

## 3. Root Cause Analysis (RCA)
- **`ISS-006`**: `AppConfig::save_to_path` (`crates/core/src/config.rs:289-294`) calls `std::fs::create_dir_all(parent)` without guarding `!parent.as_os_str().is_empty()` (unlike `crates/storage/src/pool.rs:64-66`), and does not validate non-empty `path`. On bare relative paths like `Path::new("bare_cfg.toml")`, `path.parent()` yields `Some("")`. While `rustc 1.99.1` stdlib `create_dir_all("")` returns `Ok(())`, older toolchains return `ENOENT`.
- **`ISS-007`**:
  1. **Phase jitter tick skips**: `dispatch_tick` (`crates/heartbeat/src/scheduler.rs:180-186`) compares `now_inst.duration_since(prev) >= cadence`. When `cadence() == tick_period` (e.g., 1s `EmotionTickSubscriber`), sub-ms `tokio::time::interval` jitter causes `duration_since < cadence`, skipping ~20-50% of ticks.
  2. **`tick_seq` rewind & `register()` reset**: Slow subscriber completion (`scheduler.rs:221-224`) sends `build_diagnostics(tick_seq, ...)` with dispatch-time `tick_seq`, rewinding `HeartbeatDiagnostics.tick_seq` backwards; `HeartbeatService::register` (`L124`) sends `publish_snapshot(0, None)`, resetting `tick_seq` to `0` if called after ticks start.
  3. **Unawaited shutdown & missing child token**: `HeartbeatService::spawn` (`L145-159`) breaks on `cancel.cancelled()` without tracking/awaiting in-flight subscriber tasks (allowing DB writers to overlap `db.close()` in `AppRuntime::shutdown` at `crates/app/src/runtime.rs:383-396`). `dispatch_tick` passes the root `cancel` token rather than a per-run `child_token()`, and `run_isolated_subscriber` (`L242-280`) only aborts via `abort_handle` inside the timeout arm without an `AbortOnDrop` guard.
- **`ISS-008`**:
  1. **`cancellable: false` ignored & spurious `"Operation"` failure**: `ProgressService::cancel` (`crates/progress/src/service.rs:131-146`) omits `entry.record.cancellable` check and immediately removes the entry. When a cancelled worker calls `op.fail(...)`, `OperationHandle::fail` (`L214-220`) finds no entry, defaults label to `"Operation"`, records an `OperationFailure`, and emits `DomainEvent::ProgressFailed`.
  2. **Window flash on overlapping ops**: `publish_snapshot` (`L268-278`) computes `should_show_window` solely from active entries' `elapsed >= threshold`, dropping to `false` mid-batch when Op1 completes while Op2 (`<500ms`) is still running.
  3. **Hidden 20Hz UI wakeups**: `spawn_monitor` (`L61-83`) calls `publish_snapshot` every `50ms` whenever `!entries.is_empty()`, waking the GPUI thread at 20Hz even when `should_show_window == false` or only lingering `Cancelled` workers remain.

## 4. Supporting Evidence
Pre-fix tests in [repro_config_tests.rs](file:///home/davidjackson/companion/crates/core/tests/repro_config_tests.rs), [heartbeat_tests.rs](file:///home/davidjackson/companion/crates/heartbeat/tests/heartbeat_tests.rs), and [progress_tests.rs](file:///home/davidjackson/companion/crates/progress/tests/progress_tests.rs) recorded in [wave1.md](file:///home/davidjackson/companion/engineering/verification/reproduction/wave1.md):
- `ISS-006`: On `rustc 1.99.1`, `repro_iss006_load_or_default_bare_relative_path_in_cwd` passes (`Ok(())`), confirming `config.rs:289` still lacks the explicit `!parent.as_os_str().is_empty()` guard.
- `ISS-007`: `repro_iss007_1s_cadence_does_not_skip_ticks_on_jitter` failed (`runs=10, tick_seq=12`); `repro_iss007_tick_seq_never_rewinds_on_slow_subscriber_completion` failed (`tick_seq rewound backwards from 6 to 1`).
- `ISS-008`: `repro_iss008_cancel_respects_cancellable_false` failed (`cancel()` returned `true`); `repro_iss008_cancelled_op_fail_avoids_spurious_operation_failure` failed (`label: "Operation"`, `error: "cancelled by user"`); `repro_iss008_overlapping_ops_keep_window_visible_without_drop` failed (`should_show_window` dropped to `false`).

## 5. Existing Behavior vs. Desired Behavior
| Issue | Existing Behavior | Desired Behavior |
|---|---|---|
| `ISS-006` | Calls `create_dir_all("")` on bare filenames; accepts empty path until `fs::write` | Guards `!parent.as_os_str().is_empty()` and rejects empty path with `InvalidConfig` |
| `ISS-007` | `Instant` jitter skips ticks; `tick_seq` rewinds/resets; unawaited shutdown; no child token | Integer `cadence_ticks`; atomic `send_if_modified` monotonic `tick_seq`; `JoinSet` reaped & drained before `db.close()`; child token + `AbortOnDrop` |
| `ISS-008` | `cancel()` ignores `cancellable`, causes `"Operation"` fail; window flashes; 20Hz hidden/cancelled wakeups | Refuses `!cancellable`; keeps `Cancelled` entry until handle exit; lock-synchronized `window_visible` hysteresis; monitor silent when hidden/cancelled |

## 6. Proposed Technical Correction
1. **`ISS-006` (`crates/core/src/config.rs`)**:
   - In `save_to_path`: reject `path.as_os_str().is_empty()` with `CoreError::InvalidConfig("config path must not be empty".to_owned())`, and guard directory creation with `if let Some(parent) = path.parent() && !parent.as_os_str().is_empty()`.
2. **`ISS-007` (`crates/heartbeat/src/scheduler.rs`, `crates/app/src/runtime.rs`)**:
   - Replace `last_dispatched_at: Option<Instant>` with integer tick scheduling: `cadence_ticks = cadence_ms.div_ceil(tick_period_ms).max(1)` and `next_due_tick: u64` (initialized to `latest_tick_seq.load(Ordering::Acquire).saturating_add(1)` on `register()`). Dispatch whenever `tick_seq >= entry.next_due_tick` and advance `next_due_tick = tick_seq + cadence_ticks`.
   - Store `latest_tick_seq: Arc<AtomicU64>` on `HeartbeatService`. Update `diag_tx` atomically via `diag_tx.send_if_modified(|diag| ...)` enforcing `next_snap.tick_seq >= diag.tick_seq` (zero TOCTOU rewind), and read `latest_tick_seq.load(Ordering::Acquire)` inside `build_diagnostics` so `register()` and subscriber completions never reset or rewind `tick_seq`.
   - In `HeartbeatService::spawn`: track spawned subscriber tasks in a `tokio::task::JoinSet<()>`, continuously reap completed tasks in `select!` (`Some(_) = join_set.join_next(), if !join_set.is_empty() => {}`), and on `cancel.cancelled()`, drain remaining in-flight tasks with a bounded 2s timeout (calling `join_set.abort_all()` + draining if timeout expires) before `spawn()` returns.
   - In `run_isolated_subscriber`: pass `let run_cancel = cancel.child_token();` into `HeartbeatContext.cancel`; wrap the inner `tokio::spawn` `AbortHandle` in an `AbortOnDrop` RAII guard (`impl Drop { fn drop(&mut self) { self.0.abort(); } }`); on timeout, call `run_cancel.cancel()` before dropping/aborting.
   - In `AppRuntime` (`crates/app/src/runtime.rs`): store `heartbeat_handle: Option<tokio::task::JoinHandle<()>>` (`L184`). In `AppRuntime::shutdown` (`L383-396`), call `self.shutdown.cancel()`, **await `heartbeat_handle` BEFORE `pm.flush_active_emotion_if_dirty()` and `db.close()`** (removing the arbitrary `sleep(50ms)`).
3. **`ISS-008` (`crates/progress/src/service.rs`)**:
   - Store `window_visible: bool` inside the `entries` `Mutex` (`struct EntriesState { map: HashMap<OperationId, ActiveEntry>, window_visible: bool }`), NOT a separate `AtomicBool`.
   - Send on `snap_tx` while holding locks in strict order (`entries -> recent_errors -> snap_tx`) inside `publish_snapshot` so state computation and broadcast are atomic with zero interleaving.
   - In `ProgressService::cancel(id)`: under `entries` lock, if `!entry.record.cancellable`, return `false`; otherwise set `entry.record.status = OperationStatus::Cancelled`, call `entry.cancel.cancel()`, and retain the entry until `OperationHandle` completes/fails/cancels/drops (`publish_snapshot` excludes `OperationStatus::Cancelled` entries from `snap.active`).
   - In `OperationHandle::fail`: under `entries` lock, remove entry; if its status was `OperationStatus::Cancelled` or `self.cancel.is_cancelled()`, skip pushing to `recent_errors` and skip publishing `DomainEvent::ProgressFailed`, then publish updated snapshot.
   - In `publish_snapshot`: compute `has_past_threshold` over non-cancelled entries; set `state.window_visible = !active.is_empty() && (has_past_threshold || state.window_visible)`.
   - In `spawn_monitor`: under `entries` lock, check `state.window_visible || state.map.values().any(|e| e.record.status != OperationStatus::Cancelled && e.record.started_at.elapsed() >= inner.threshold)`. Only call `publish_snapshot` when true, yielding **0** 20Hz wakeups when hidden or only cancelled handles remain.

## 7. Affected Files, Functions & Line References
- `crates/core/src/config.rs`: `AppConfig::save_to_path` (`L287-301`), `AppConfig::load_or_default` (`L268-284`).
- `crates/heartbeat/src/scheduler.rs`: `RegisteredSubscriber` (`L49-54`), `HeartbeatService::{register,spawn}` (`L100-161`), `dispatch_tick` (`L169-226`), `run_isolated_subscriber` (`L228-290`), `build_diagnostics` (`L292-310`).
- `crates/app/src/runtime.rs`: `AppRuntime` struct (`L45-61`), `start` (`L184`), `shutdown` (`L383-396`).
- `crates/progress/src/service.rs`: `Inner` (`L28-34`), `ProgressService::{spawn_monitor,cancel}` (`L61-83, L131-146`), `OperationHandle::{fail,complete,cancel,drop}` (`L202-264`), `publish_snapshot` (`L266-293`).

## 8. Architectural & Layering Implications
Changes remain strictly inside existing crate layers (`core` Layer 0, `heartbeat`/`progress` Layer 2, `app` Layer 4). Zero new dependencies; `#![deny(missing_docs)]`, `#![forbid(unsafe_code)]`, and `<= 500` lines/file preserved.

## 9. Performance & Resource Implications
- Eliminating hidden/cancelled 20Hz `watch` sends removes unnecessary wakeups and `Vec` allocations on the GPUI thread.
- Continuous `JoinSet::join_next()` reaping keeps `HeartbeatService` memory O(active subscribers) across multi-day runs.
- Integer `u64` tick scheduling removes per-subscriber `Instant::duration_since` overhead.

## 10. Compatibility & Migration Implications
Zero SQLite migrations or public struct/trait signature changes (`ProgressSnapshot`, `HeartbeatDiagnostics`, `AppConfig`, `HeartbeatService`, `ProgressService`, `OperationHandle`).

## 11. Regression Risks & Mitigations
- **Risk**: Holding `entries` mutex across `snap_tx.send(...)` could contend if `watch::Sender::send` blocked. **Mitigation**: `tokio::sync::watch::Sender::send` is synchronous, non-blocking, lock-free-friendly, and fast; `entries -> recent_errors -> snap_tx` lock order is strictly acyclic.
- **Risk**: Unresponsive subscriber hanging `JoinSet` drain at shutdown. **Mitigation**: Bounded 2s drain timeout followed by `join_set.abort_all()`.
- **Risk**: `register()` after `spawn()` starts. **Mitigation**: Reads `latest_tick_seq` atomically for both `next_due_tick` and `build_diagnostics`.

## 12. Alternatives Considered & Rejections
1. **Separate `AtomicBool` for `window_visible`**: Rejected due to race window between reading `entries`, updating `AtomicBool`, and sending `snap_tx`.
2. **Polling `JoinSet` only on shutdown**: Rejected because completed handles would accumulate in memory over long uptimes.
3. **Tolerance slack (`cadence - 50ms`) on `Instant`**: Rejected in favor of exact integer `cadence_ticks`.

## 13. Testing Methodology
Unit and integration tests in `crates/core/tests/repro_config_tests.rs`, `crates/heartbeat/tests/heartbeat_tests.rs`, `crates/progress/tests/progress_tests.rs`, and `crates/app/tests/e2e_lifecycle.rs` covering determinism, monotonic watch updates, shutdown ordering, cooperative timeouts, and zero-noise hidden monitoring.

## 14. Acceptance Criteria
1. `repro_iss006`, `repro_iss007_*`, and `repro_iss008_*` tests all pass.
2. Additional acceptance tests verify: `HeartbeatService::spawn()` awaits in-flight subscriber completion on shutdown before returning; timeout cancels per-run `child_token()` cooperatively; `register()` after active ticks preserves `diag.tick_seq` (never resets to `0`); `ProgressService::spawn_monitor` emits `0` `watch` notifications while active ops remain below `visibility_threshold_ms` or after cancellation.
3. `./scripts/verify.sh` passes all 8 gates.

## 15. Rollback Strategy
Self-contained within `config.rs`, `scheduler.rs`, `runtime.rs`, and `service.rs`; clean `git revert` restores baseline without schema impact.

## 16. Explicit Implementation Contract
- **Permitted Modifications (Stage B)**: `crates/core/src/config.rs`, `crates/heartbeat/src/scheduler.rs`, `crates/progress/src/service.rs`, `crates/app/src/runtime.rs` (store/await `heartbeat_handle` before emotion flush & `db.close()`), and additive tests in `crates/{core,heartbeat,progress,app}/tests/`.
- **Prohibited Modifications**: Do NOT change `ProgressSnapshot`, `OperationRecord`, `HeartbeatDiagnostics`, `SubscriberStats`, `AppConfig` fields, or `crates/ui/**`. Zero files `> 500` lines.
- **Preserved Interfaces**: Public signatures on `AppConfig`, `HeartbeatService`, `HeartbeatSubscriber`, `ProgressService`, and `OperationHandle` remain backward-compatible.
- **Tests That Must Pass**: `cargo test -p companion-core -p companion-heartbeat -p companion-progress -p companion --test e2e_lifecycle`, plus full `./scripts/verify.sh`.

## 17. Sign-Off Checklist
- [ ] `ISS-006`, `ISS-007`, `ISS-008` implemented within Contract
- [ ] All pre-fix reproduction and §14 acceptance tests pass
- [ ] Zero files > 500 lines; `#![deny(missing_docs)]` and `#![forbid(unsafe_code)]` intact
- [ ] `./scripts/verify.sh` 8/8 gates pass
