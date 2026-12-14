//! `ProgressService` registry, threshold monitor, and RAII `OperationHandle`.
//!
//! 1. Responsibility: Manages concurrent tracked operations and visibility threshold transitions.
//! 2. Why it exists: Automatically shows/hides the progress window and propagates failures cleanly.
//! 3. Architectural boundaries: Background Tokio service; communicates via `watch` and `EventBus`.
//! 4. Dependencies: `tokio`, `tokio-util`, `chrono`, `tracing`, `dreadnought-core`.
//! 5. Relationships: Used across `crates/app` and future Phase 2-6 subsystems.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use dreadnought_core::{DomainEvent, EventBus, OperationId};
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

struct Inner {
    threshold: Duration,
    entries: Mutex<HashMap<OperationId, ActiveEntry>>,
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
                entries: Mutex::new(HashMap::new()),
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
                        let has_active = inner
                            .entries
                            .lock()
                            .map(|m| !m.is_empty())
                            .unwrap_or(false);
                        if has_active {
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
        if let Ok(mut map) = self.inner.entries.lock() {
            map.insert(
                id,
                ActiveEntry {
                    record,
                    cancel: cancel.clone(),
                },
            );
        }
        publish_snapshot(&self.inner);
        OperationHandle {
            id,
            cancel,
            inner: Arc::clone(&self.inner),
            finished: false,
        }
    }

    /// Requests cancellation of an active operation by ID (e.g., from UI Cancel button).
    pub fn cancel(&self, id: OperationId) -> bool {
        let found = if let Ok(mut map) = self.inner.entries.lock() {
            if let Some(entry) = map.remove(&id) {
                entry.cancel.cancel();
                true
            } else {
                false
            }
        } else {
            false
        };
        if found {
            publish_snapshot(&self.inner);
        }
        found
    }

    /// Clears acknowledged error banners from `recent_errors`.
    pub fn dismiss_error(&self, id: OperationId) {
        if let Ok(mut errs) = self.inner.recent_errors.lock() {
            errs.retain(|e| e.id != id);
        }
        publish_snapshot(&self.inner);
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
        if let Ok(mut map) = self.inner.entries.lock()
            && let Some(entry) = map.get_mut(&self.id)
        {
            entry.record.state = OperationProgress::Determinate { completed, total };
        }
        publish_snapshot(&self.inner);
    }

    /// Updates indeterminate status subtitle.
    pub fn set_indeterminate(&self, detail: impl Into<String>) {
        if let Ok(mut map) = self.inner.entries.lock()
            && let Some(entry) = map.get_mut(&self.id)
        {
            entry.record.state = OperationProgress::Indeterminate(Some(detail.into()));
        }
        publish_snapshot(&self.inner);
    }

    /// Marks the operation completed and removes it from the active list.
    pub fn complete(mut self) {
        self.finished = true;
        if let Ok(mut map) = self.inner.entries.lock() {
            map.remove(&self.id);
        }
        publish_snapshot(&self.inner);
    }

    /// Marks the operation failed, closes its active entry, and surfaces the exact error.
    pub fn fail(mut self, error: impl Into<String>) {
        self.finished = true;
        let err_msg = error.into();
        let label = if let Ok(mut map) = self.inner.entries.lock() {
            map.remove(&self.id)
                .map(|e| e.record.label)
                .unwrap_or_else(|| "Operation".to_owned())
        } else {
            "Operation".to_owned()
        };

        tracing::error!(operation_id = %self.id, label = %label, error = %err_msg, "Tracked operation failed");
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
        self.inner.event_bus.publish(DomainEvent::ProgressFailed {
            operation_id: self.id,
            label,
            error: err_msg,
        });
        publish_snapshot(&self.inner);
    }

    /// Explicitly cancels the operation and removes it from the active list.
    pub fn cancel(mut self) {
        self.finished = true;
        self.cancel.cancel();
        if let Ok(mut map) = self.inner.entries.lock() {
            map.remove(&self.id);
        }
        publish_snapshot(&self.inner);
    }
}

impl Drop for OperationHandle {
    fn drop(&mut self) {
        if !self.finished {
            self.cancel.cancel();
            if let Ok(mut map) = self.inner.entries.lock() {
                map.remove(&self.id);
            }
            publish_snapshot(&self.inner);
        }
    }
}

fn publish_snapshot(inner: &Arc<Inner>) {
    let mut active = Vec::new();
    let mut should_show = false;

    if let Ok(mut map) = inner.entries.lock() {
        for entry in map.values_mut() {
            let elapsed = entry.record.started_at.elapsed();
            entry.record.elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
            if elapsed >= inner.threshold {
                should_show = true;
            }
            active.push(entry.record.clone());
        }
    }
    active.sort_by_key(|r| r.started_at);

    let recent_errors = inner
        .recent_errors
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();

    let _ = inner.snap_tx.send(ProgressSnapshot {
        active,
        should_show_window: should_show,
        recent_errors,
    });
}
