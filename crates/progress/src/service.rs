//! `ProgressService` registry, threshold monitor, and RAII `OperationHandle`.
//!
//! 1. Responsibility: Manages concurrent tracked operations and visibility threshold transitions.
//! 2. Why it exists: Automatically shows/hides the progress window and propagates failures cleanly.
//! 3. Architectural boundaries: Background Tokio service; communicates via `watch` and `EventBus`.
//! 4. Dependencies: `tokio`, `tokio-util`, `chrono`, `tracing`, `companion-core`.
//! 5. Relationships: Used across `crates/app` and future Phase 2-6 subsystems.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use companion_core::{DomainEvent, EventBus, OperationId};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::model::{
    OperationFailure, OperationKind, OperationProgress, OperationRecord, OperationStatus,
    ProgressSnapshot,
};

struct ActiveEntry {
    record: OperationRecord,
    cancel: CancellationToken,
}

struct EntriesState {
    map: HashMap<OperationId, ActiveEntry>,
    window_visible: bool,
}

struct Inner {
    threshold: Duration,
    entries: Mutex<EntriesState>,
    recent_errors: Mutex<Vec<OperationFailure>>,
    snap_tx: watch::Sender<ProgressSnapshot>,
    event_bus: EventBus,
}

/// Centralized registry for tracking long-running operations.
#[derive(Clone)]
pub struct ProgressService {
    inner: Arc<Inner>,
    snap_rx: watch::Receiver<ProgressSnapshot>,
}

impl ProgressService {
    /// Creates a new `ProgressService` with `visibility_threshold_ms` and an [`EventBus`].
    #[must_use]
    pub fn new(visibility_threshold_ms: u64, event_bus: EventBus) -> Self {
        let (snap_tx, snap_rx) = watch::channel(ProgressSnapshot::default());
        Self {
            inner: Arc::new(Inner {
                threshold: Duration::from_millis(visibility_threshold_ms),
                entries: Mutex::new(EntriesState {
                    map: HashMap::new(),
                    window_visible: false,
                }),
                recent_errors: Mutex::new(Vec::new()),
                snap_tx,
                event_bus,
            }),
            snap_rx,
        }
    }

    /// Spawns the lightweight background monitor that updates elapsed timers and visibility thresholds.
    pub fn spawn_monitor(&self, shutdown: CancellationToken) -> tokio::task::JoinHandle<()> {
        let inner = Arc::clone(&self.inner);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(50));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => break,
                    _ = interval.tick() => {
                        let should_publish = inner
                            .entries
                            .lock()
                            .map(|state| {
                                state.window_visible
                                    || state.map.values().any(|entry| {
                                        entry.record.status != OperationStatus::Cancelled
                                            && entry.record.started_at.elapsed() >= inner.threshold
                                    })
                            })
                            .unwrap_or(false);
                        if should_publish {
                            publish_snapshot(&inner);
                        }
                    }
                }
            }
        })
    }

    /// Returns a reactive snapshot receiver for the UI.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<ProgressSnapshot> {
        self.snap_rx.clone()
    }

    /// Starts tracking a new operation and returns its RAII [`OperationHandle`].
    #[must_use]
    pub fn start(
        &self,
        label: impl Into<String>,
        kind: OperationKind,
        cancellable: bool,
    ) -> OperationHandle {
        let id = OperationId::new();
        let cancel = CancellationToken::new();
        let now = Instant::now();
        let record = OperationRecord {
            id,
            label: label.into(),
            kind,
            state: OperationProgress::Indeterminate(None),
            started_at: now,
            elapsed_ms: 0,
            status: OperationStatus::Running,
            cancellable,
        };
        if let Ok(mut state) = self.inner.entries.lock() {
            state.map.insert(
                id,
                ActiveEntry {
                    record,
                    cancel: cancel.clone(),
                },
            );
            publish_snapshot_locked(&mut state, &self.inner);
        }
        OperationHandle {
            id,
            cancel,
            inner: Arc::clone(&self.inner),
            finished: false,
        }
    }

    /// Requests cancellation of an active operation by ID (e.g., from UI Cancel button).
    pub fn cancel(&self, id: OperationId) -> bool {
        if let Ok(mut state) = self.inner.entries.lock() {
            let Some(entry) = state.map.get_mut(&id) else {
                return false;
            };
            if !entry.record.cancellable {
                return false;
            }
            entry.record.status = OperationStatus::Cancelled;
            entry.cancel.cancel();
            publish_snapshot_locked(&mut state, &self.inner);
            return true;
        }
        false
    }

    /// Clears acknowledged error banners from `recent_errors`.
    pub fn dismiss_error(&self, id: OperationId) {
        if let Ok(mut state) = self.inner.entries.lock() {
            if let Ok(mut errs) = self.inner.recent_errors.lock() {
                errs.retain(|e| e.id != id);
            }
            publish_snapshot_locked(&mut state, &self.inner);
        }
    }
}

/// RAII handle for an active tracked operation.
///
/// Automatically marks the operation cancelled and removes it if dropped without calling
/// [`OperationHandle::complete`], [`OperationHandle::fail`], or [`OperationHandle::cancel`].
pub struct OperationHandle {
    id: OperationId,
    cancel: CancellationToken,
    inner: Arc<Inner>,
    finished: bool,
}

impl OperationHandle {
    /// Returns the operation ID.
    #[must_use]
    pub const fn id(&self) -> OperationId {
        self.id
    }

    /// Returns a clone of the operation's [`CancellationToken`].
    #[must_use]
    pub fn cancellation_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Updates determinate progress (`completed / total`).
    pub fn set_progress(&self, completed: u64, total: u64) {
        if let Ok(mut state) = self.inner.entries.lock() {
            if let Some(entry) = state.map.get_mut(&self.id) {
                entry.record.state = OperationProgress::Determinate { completed, total };
            }
            publish_snapshot_locked(&mut state, &self.inner);
        }
    }

    /// Updates indeterminate status subtitle.
    pub fn set_indeterminate(&self, detail: impl Into<String>) {
        if let Ok(mut state) = self.inner.entries.lock() {
            if let Some(entry) = state.map.get_mut(&self.id) {
                entry.record.state = OperationProgress::Indeterminate(Some(detail.into()));
            }
            publish_snapshot_locked(&mut state, &self.inner);
        }
    }

    /// Marks the operation completed and removes it from the active list.
    pub fn complete(mut self) {
        self.finished = true;
        if let Ok(mut state) = self.inner.entries.lock() {
            state.map.remove(&self.id);
            publish_snapshot_locked(&mut state, &self.inner);
        }
    }

    /// Marks the operation failed, closes its active entry, and surfaces the exact error.
    pub fn fail(mut self, error: impl Into<String>) {
        self.finished = true;
        let err_msg = error.into();
        let mut emit_event = None;
        if let Ok(mut state) = self.inner.entries.lock() {
            let removed = state.map.remove(&self.id);
            let was_cancelled = removed
                .as_ref()
                .is_some_and(|e| e.record.status == OperationStatus::Cancelled)
                || self.cancel.is_cancelled();
            if !was_cancelled {
                let label = removed
                    .map(|e| e.record.label)
                    .unwrap_or_else(|| "Operation".to_owned());
                tracing::error!(
                    operation_id = %self.id,
                    label = %label,
                    error = %err_msg,
                    "Tracked operation failed"
                );
                if let Ok(mut errs) = self.inner.recent_errors.lock() {
                    errs.push(OperationFailure {
                        id: self.id,
                        label: label.clone(),
                        error: err_msg.clone(),
                        failed_at: Utc::now(),
                    });
                    if errs.len() > 20 {
                        let overflow = errs.len() - 20;
                        errs.drain(..overflow);
                    }
                }
                emit_event = Some(DomainEvent::ProgressFailed {
                    operation_id: self.id,
                    label,
                    error: err_msg,
                });
            }
            publish_snapshot_locked(&mut state, &self.inner);
        }
        if let Some(ev) = emit_event {
            self.inner.event_bus.publish(ev);
        }
    }

    /// Explicitly cancels the operation and removes it from the active list.
    pub fn cancel(mut self) {
        self.finished = true;
        self.cancel.cancel();
        if let Ok(mut state) = self.inner.entries.lock() {
            state.map.remove(&self.id);
            publish_snapshot_locked(&mut state, &self.inner);
        }
    }
}

impl Drop for OperationHandle {
    fn drop(&mut self) {
        if !self.finished {
            self.cancel.cancel();
            if let Ok(mut state) = self.inner.entries.lock() {
                state.map.remove(&self.id);
                publish_snapshot_locked(&mut state, &self.inner);
            }
        }
    }
}

fn publish_snapshot(inner: &Inner) {
    if let Ok(mut state) = inner.entries.lock() {
        publish_snapshot_locked(&mut state, inner);
    }
}

fn publish_snapshot_locked(state: &mut EntriesState, inner: &Inner) {
    let mut active = Vec::new();
    let mut has_past_threshold = false;

    for entry in state.map.values_mut() {
        if entry.record.status == OperationStatus::Cancelled {
            continue;
        }
        let elapsed = entry.record.started_at.elapsed();
        entry.record.elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        if elapsed >= inner.threshold {
            has_past_threshold = true;
        }
        active.push(entry.record.clone());
    }
    active.sort_by_key(|r| r.started_at);
    state.window_visible = !active.is_empty() && (has_past_threshold || state.window_visible);

    let recent_errors = inner
        .recent_errors
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();

    let _ = inner.snap_tx.send(ProgressSnapshot {
        active,
        should_show_window: state.window_visible,
        recent_errors,
    });
}
