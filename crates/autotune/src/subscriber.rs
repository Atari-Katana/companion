//! Heartbeat subscriber firing [`CompanionAutotuner`] strictly every 5 heartbeats.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use companion_core::tuning::current_tuning;
use companion_core::{DomainEvent, EventBus};
use companion_heartbeat::{HeartbeatContext, HeartbeatSubscriber, SubscriberError};

use crate::engine::CompanionAutotuner;

/// Async callback persisting serialized `TuningConfig` JSON after successful cycles.
pub type PersistProfileCallback =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Periodic subscriber invoking [`CompanionAutotuner`] once every `autotune.heartbeat_cadence` (default 5) heartbeats.
pub struct AutotuneHeartbeatSubscriber {
    tuner: Arc<CompanionAutotuner>,
    event_bus: EventBus,
    tick_period: Duration,
    observed_heartbeats: AtomicU64,
    persist_cb: Option<PersistProfileCallback>,
}

impl AutotuneHeartbeatSubscriber {
    /// Creates a new subscriber running at the standard 1-second heartbeat cadence (firing on every 5th beat).
    #[must_use]
    pub fn new(
        tuner: Arc<CompanionAutotuner>,
        event_bus: EventBus,
        persist_cb: Option<PersistProfileCallback>,
    ) -> Self {
        Self::with_tick_period(Duration::from_secs(1), tuner, event_bus, persist_cb)
    }

    /// Creates a new subscriber with an explicit tick period (useful for deterministic fast tests).
    #[must_use]
    pub fn with_tick_period(
        tick_period: Duration,
        tuner: Arc<CompanionAutotuner>,
        event_bus: EventBus,
        persist_cb: Option<PersistProfileCallback>,
    ) -> Self {
        Self {
            tuner,
            event_bus,
            tick_period: tick_period.max(Duration::from_millis(10)),
            observed_heartbeats: AtomicU64::new(0),
            persist_cb,
        }
    }

    /// Returns total heartbeat ticks observed by this subscriber.
    #[must_use]
    pub fn observed_heartbeats(&self) -> u64 {
        self.observed_heartbeats.load(Ordering::Acquire)
    }
}

#[async_trait]
impl HeartbeatSubscriber for AutotuneHeartbeatSubscriber {
    fn id(&self) -> &'static str {
        "companion_autotuner"
    }

    fn cadence(&self) -> Duration {
        self.tick_period
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(4)
    }

    async fn on_tick(&self, ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        let count = self.observed_heartbeats.fetch_add(1, Ordering::AcqRel) + 1;
        let cfg = current_tuning();
        let cadence = cfg.autotune.heartbeat_cadence.max(1);
        if !count.is_multiple_of(cadence) || !cfg.autotune.enabled {
            return Ok(());
        }

        let tuner = Arc::clone(&self.tuner);
        let seq = ctx.tick_seq;
        let report = tokio::task::spawn_blocking(move || tuner.run_cycle(seq))
            .await
            .map_err(|e| SubscriberError::Failed(e.to_string()))?;
        let tuned_key = report
            .next_trial_key
            .clone()
            .or_else(|| report.evaluated_key.clone())
            .unwrap_or_else(|| "none".to_owned());

        tracing::debug!(
            cycle = report.cycle,
            tick_seq = report.tick_seq,
            composite = report.composite_score,
            throughput = report.throughput_score,
            accuracy = report.accuracy_score,
            tuned_key = %tuned_key,
            accepted = report.accepted,
            "Autotuner cycle completed on 5-heartbeat cadence"
        );

        self.event_bus.publish(DomainEvent::AutotuneCycleCompleted {
            cycle: report.cycle,
            tick_seq: report.tick_seq,
            composite_score: report.composite_score,
            throughput_score: report.throughput_score,
            accuracy_score: report.accuracy_score,
            tuned_key,
            accepted: report.accepted,
        });

        if report.accepted
            && current_tuning().storage.persist_autotune_profile
            && let Some(cb) = &self.persist_cb
            && let Ok(json) = current_tuning().to_json()
        {
            cb(json).await;
        }

        Ok(())
    }
}
