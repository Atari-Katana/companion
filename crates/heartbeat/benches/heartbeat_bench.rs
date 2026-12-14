//! Criterion benchmarks for HeartbeatService tick dispatch overhead.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use criterion::{Criterion, criterion_group, criterion_main};
use dreadnought_heartbeat::{
    HeartbeatContext, HeartbeatService, HeartbeatSubscriber, SubscriberError,
};
use tokio_util::sync::CancellationToken;

struct NoopSub;

#[async_trait]
impl HeartbeatSubscriber for NoopSub {
    fn id(&self) -> &'static str {
        "noop"
    }
    fn cadence(&self) -> Duration {
        Duration::from_secs(60)
    }
    fn timeout(&self) -> Duration {
        Duration::from_secs(1)
    }
    async fn on_tick(&self, _ctx: HeartbeatContext) -> Result<(), SubscriberError> {
        Ok(())
    }
}

fn bench_heartbeat_register_and_snapshot(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let _guard = rt.enter();
    let cancel = CancellationToken::new();
    let svc = HeartbeatService::new(cancel);
    for _ in 0..8 {
        svc.register(Arc::new(NoopSub));
    }
    let rx = svc.diagnostics();
    c.bench_function("heartbeat_diagnostics_snapshot_read", |b| {
        b.iter(|| {
            let snap = rx.borrow().clone();
            assert_eq!(snap.subscribers.len(), 8);
        });
    });
}

criterion_group!(benches, bench_heartbeat_register_and_snapshot);
criterion_main!(benches);
