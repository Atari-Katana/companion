//! Integration tests verifying heartbeat cadence, overlap guard, panic isolation, and timeouts.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use companion_heartbeat::{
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

struct ExactCadenceSub {
    cadence: Duration,
    runs: Arc<AtomicUsize>,
}

#[async_trait]
impl HeartbeatSubscriber for ExactCadenceSub {
    fn id(&self) -> &'static str {
        "exact_cadence"
    }
    fn cadence(&self) -> Duration {
        self.cadence
    }
    fn timeout(&self) -> Duration {
        Duration::from_millis(200)
    }
    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        self.runs.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
}

struct SlowSeqSub;

#[async_trait]
impl HeartbeatSubscriber for SlowSeqSub {
    fn id(&self) -> &'static str {
        "slow_seq"
    }
    fn cadence(&self) -> Duration {
        Duration::from_millis(20)
    }
    fn timeout(&self) -> Duration {
        Duration::from_millis(500)
    }
    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        tokio::time::sleep(Duration::from_millis(110)).await;
        Ok(())
    }
}

#[tokio::test]
async fn repro_iss007_1s_cadence_does_not_skip_ticks_on_jitter() {
    let cancel = CancellationToken::new();
    let period = Duration::from_millis(30);
    let svc = HeartbeatService::with_tick_period(period, cancel.clone());
    let runs = Arc::new(AtomicUsize::new(0));
    svc.register(Arc::new(ExactCadenceSub {
        cadence: period,
        runs: Arc::clone(&runs),
    }));

    let handle = svc.spawn();
    tokio::time::sleep(Duration::from_millis(350)).await;
    cancel.cancel();
    handle.await.expect("scheduler exit");

    let diag = svc.diagnostics().borrow().clone();
    let total_ticks = diag.tick_seq;
    let actual_runs = runs.load(Ordering::Acquire) as u64;
    assert!(total_ticks >= 8, "expected >=8 ticks, got {total_ticks}");
    assert!(
        actual_runs + 1 >= total_ticks,
        "1:1 cadence subscriber skipped ticks due to Instant jitter: runs={actual_runs}, tick_seq={total_ticks}"
    );
}

#[tokio::test]
async fn repro_iss007_tick_seq_never_rewinds_on_slow_subscriber_completion() {
    let cancel = CancellationToken::new();
    let svc = HeartbeatService::with_tick_period(Duration::from_millis(20), cancel.clone());
    svc.register(Arc::new(SlowSeqSub));

    let mut rx = svc.diagnostics();
    let handle = svc.spawn();

    let mut max_seen = 0_u64;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(220);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(())) = tokio::time::timeout(Duration::from_millis(50), rx.changed()).await {
            let seq = rx.borrow().tick_seq;
            assert!(
                seq >= max_seen,
                "tick_seq rewound backwards from {max_seen} to {seq} on slow subscriber completion"
            );
            max_seen = seq;
        }
    }

    cancel.cancel();
    handle.await.expect("scheduler exit");
    assert!(max_seen >= 4);
}

use std::sync::atomic::AtomicBool;

struct ChildTokenGuard<'a>(&'a CancellationToken, &'a AtomicBool);

impl Drop for ChildTokenGuard<'_> {
    fn drop(&mut self) {
        if self.0.is_cancelled() {
            self.1.store(true, Ordering::Release);
        }
    }
}

struct TimeoutChildTokenSub {
    started: Arc<tokio::sync::Notify>,
    child_cancelled_on_drop: Arc<AtomicBool>,
}

#[async_trait]
impl HeartbeatSubscriber for TimeoutChildTokenSub {
    fn id(&self) -> &'static str {
        "timeout_child_token"
    }
    fn cadence(&self) -> Duration {
        Duration::from_millis(20)
    }
    fn timeout(&self) -> Duration {
        Duration::from_millis(30)
    }
    async fn on_tick(&self, ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        let _drop_guard = ChildTokenGuard(&ctx.cancel, &self.child_cancelled_on_drop);
        self.started.notify_one();
        tokio::time::sleep(Duration::from_millis(400)).await;
        Ok(())
    }
}

struct GracefulDrainSub {
    started: Arc<tokio::sync::Notify>,
    finished: Arc<AtomicBool>,
}

#[async_trait]
impl HeartbeatSubscriber for GracefulDrainSub {
    fn id(&self) -> &'static str {
        "graceful_drain"
    }
    fn cadence(&self) -> Duration {
        Duration::from_millis(20)
    }
    fn timeout(&self) -> Duration {
        Duration::from_millis(500)
    }
    async fn on_tick(&self, ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        self.started.notify_one();
        ctx.cancel.cancelled().await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        self.finished.store(true, Ordering::Release);
        Ok(())
    }
}

#[tokio::test]
async fn accept_iss007_shutdown_drains_tasks_child_token_cancels_and_late_register_keeps_seq() {
    let cancel = CancellationToken::new();
    let svc = HeartbeatService::with_tick_period(Duration::from_millis(20), cancel.clone());
    let timeout_started = Arc::new(tokio::sync::Notify::new());
    let child_cancelled = Arc::new(AtomicBool::new(false));
    let drain_started = Arc::new(tokio::sync::Notify::new());
    let drain_finished = Arc::new(AtomicBool::new(false));

    svc.register(Arc::new(TimeoutChildTokenSub {
        started: Arc::clone(&timeout_started),
        child_cancelled_on_drop: Arc::clone(&child_cancelled),
    }));
    svc.register(Arc::new(GracefulDrainSub {
        started: Arc::clone(&drain_started),
        finished: Arc::clone(&drain_finished),
    }));

    let handle = svc.spawn();
    timeout_started.notified().await;
    drain_started.notified().await;
    tokio::time::sleep(Duration::from_millis(60)).await;

    assert!(
        child_cancelled.load(Ordering::Acquire),
        "timeout must cancel per-run child_token without cancelling scheduler token"
    );
    assert!(!cancel.is_cancelled());

    let seq_before_reg = svc.diagnostics().borrow().tick_seq;
    assert!(seq_before_reg >= 1);
    svc.register(Arc::new(ExactCadenceSub {
        cadence: Duration::from_millis(20),
        runs: Arc::new(AtomicUsize::new(0)),
    }));
    assert!(
        svc.diagnostics().borrow().tick_seq >= seq_before_reg,
        "late register() reset tick_seq"
    );

    cancel.cancel();
    handle.await.expect("scheduler exit");
    assert!(
        drain_finished.load(Ordering::Acquire),
        "spawn() returned before in-flight subscriber drained"
    );
}
