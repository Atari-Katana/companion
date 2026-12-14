//! Integration tests verifying heartbeat cadence, overlap guard, panic isolation, and timeouts.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use dreadnought_heartbeat::{
    HeartbeatContext, HeartbeatService, HeartbeatSubscriber, SubscriberError,
};
use tokio_util::sync::CancellationToken;

struct HealthySub(Arc<AtomicUsize>);

#[async_trait]
impl HeartbeatSubscriber for HealthySub {
    fn id(&self) -> &'static str {
        "healthy"
    }
    fn cadence(&self) -> Duration {
        Duration::from_millis(25)
    }
    fn timeout(&self) -> Duration {
        Duration::from_millis(200)
    }
    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        self.0.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
}

struct PanickingSub;

#[async_trait]
impl HeartbeatSubscriber for PanickingSub {
    fn id(&self) -> &'static str {
        "panicker"
    }
    fn cadence(&self) -> Duration {
        Duration::from_millis(25)
    }
    fn timeout(&self) -> Duration {
        Duration::from_millis(200)
    }
    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        panic!("intentional subscriber panic");
    }
}

struct SlowOverlapSub {
    active: Arc<AtomicUsize>,
    max_concurrent: Arc<AtomicUsize>,
}

#[async_trait]
impl HeartbeatSubscriber for SlowOverlapSub {
    fn id(&self) -> &'static str {
        "slow_overlap"
    }
    fn cadence(&self) -> Duration {
        Duration::from_millis(20)
    }
    fn timeout(&self) -> Duration {
        Duration::from_millis(500)
    }
    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        let now = self.active.fetch_add(1, Ordering::AcqRel) + 1;
        self.max_concurrent.fetch_max(now, Ordering::AcqRel);
        tokio::time::sleep(Duration::from_millis(90)).await;
        self.active.fetch_sub(1, Ordering::AcqRel);
        Ok(())
    }
}

struct TimeoutSub;

#[async_trait]
impl HeartbeatSubscriber for TimeoutSub {
    fn id(&self) -> &'static str {
        "timeouter"
    }
    fn cadence(&self) -> Duration {
        Duration::from_millis(25)
    }
    fn timeout(&self) -> Duration {
        Duration::from_millis(30)
    }
    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        tokio::time::sleep(Duration::from_millis(300)).await;
        Ok(())
    }
}

#[tokio::test]
async fn panic_timeout_and_overlap_are_isolated_from_healthy_subscribers() {
    let cancel = CancellationToken::new();
    let svc = HeartbeatService::with_tick_period(Duration::from_millis(20), cancel.clone());

    let healthy_count = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let max_concurrent = Arc::new(AtomicUsize::new(0));

    svc.register(Arc::new(HealthySub(Arc::clone(&healthy_count))));
    svc.register(Arc::new(PanickingSub));
    svc.register(Arc::new(SlowOverlapSub {
        active: Arc::clone(&active),
        max_concurrent: Arc::clone(&max_concurrent),
    }));
    svc.register(Arc::new(TimeoutSub));

    let handle = svc.spawn();
    tokio::time::sleep(Duration::from_millis(240)).await;
    cancel.cancel();
    handle.await.expect("scheduler clean exit");

    assert!(healthy_count.load(Ordering::Acquire) >= 3);
    assert_eq!(max_concurrent.load(Ordering::Acquire), 1);

    let diag = svc.diagnostics().borrow().clone();
    assert!(diag.tick_seq >= 3);

    let panicker = diag
        .subscribers
        .iter()
        .find(|s| s.id == "panicker")
        .unwrap();
    assert!(panicker.panic_count >= 1);

    let slow = diag
        .subscribers
        .iter()
        .find(|s| s.id == "slow_overlap")
        .unwrap();
    assert!(slow.overlap_skip_count >= 1);

    let timeouter = diag
        .subscribers
        .iter()
        .find(|s| s.id == "timeouter")
        .unwrap();
    assert!(timeouter.timeout_count >= 1);
}
