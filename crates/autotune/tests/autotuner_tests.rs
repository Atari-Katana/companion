use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use companion_autotune::{
    AutotuneHeartbeatSubscriber, CompanionAutotuner, PersistProfileCallback,
    run_local_microbenchmarks,
};
use companion_core::tuning::{TelemetrySnapshot, TuningConfig, install_tuning, reset_tuning};
use companion_core::{DomainEvent, EventBus};
use companion_heartbeat::HeartbeatService;
use tokio_util::sync::CancellationToken;

static AUTOTUNE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn subscriber_fires_strictly_every_5_heartbeats_and_persists() {
    let _g = AUTOTUNE_LOCK.lock().await;
    reset_tuning();

    let bus = EventBus::new(64);
    let mut rx = bus.subscribe();
    let persist_calls = Arc::new(AtomicUsize::new(0));
    let persist_c = Arc::clone(&persist_calls);
    let persist_cb: PersistProfileCallback = Arc::new(move |_json| {
        let p = Arc::clone(&persist_c);
        Box::pin(async move {
            p.fetch_add(1, Ordering::AcqRel);
        })
    });

    let tuner = Arc::new(CompanionAutotuner::new());
    let sub = Arc::new(AutotuneHeartbeatSubscriber::with_tick_period(
        Duration::from_millis(20),
        Arc::clone(&tuner),
        bus,
        Some(persist_cb),
    ));

    let cancel = CancellationToken::new();
    let hb = HeartbeatService::with_tick_period(Duration::from_millis(20), cancel.clone());
    hb.register(Arc::clone(&sub) as Arc<dyn companion_heartbeat::HeartbeatSubscriber>);
    let handle = hb.spawn();

    let mut events = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while events.len() < 2 && tokio::time::Instant::now() < deadline {
        if let Ok(Ok(DomainEvent::AutotuneCycleCompleted {
            cycle, tick_seq, ..
        })) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
        {
            events.push((cycle, tick_seq));
        }
    }

    cancel.cancel();
    let _ = handle.await;

    assert!(events.len() >= 2, "expected >=2 autotune cycles");
    assert_eq!(events[0].0, 1);
    assert_eq!(events[1].0, 2);
    assert!(sub.observed_heartbeats() >= 10);
    assert_eq!(
        tuner.cycle_count(),
        sub.observed_heartbeats() / 5,
        "tuner must fire strictly once per 5 heartbeats"
    );
    assert!(persist_calls.load(Ordering::Acquire) >= 2);
    reset_tuning();
}

#[test]
fn pressure_driven_optimization_and_regression_rollback_work() {
    let _g = AUTOTUNE_LOCK.blocking_lock();
    reset_tuning();

    let tuner = CompanionAutotuner::new();
    let mut pressured = TelemetrySnapshot::default();
    pressured.ema_ttft_ms = 420.0;
    pressured.ema_decode_tok_s = 40.0;
    pressured.context_clean_packs = 2;
    pressured.context_truncated_packs = 6;
    pressured.embed_cache_hits = 1;
    pressured.embed_cache_misses = 20;

    let mut cfg_check = TuningConfig::default();
    cfg_check.autotune.microbench_enabled = false;
    install_tuning(cfg_check);

    let first = tuner.evaluate_cycle_with_snapshot(5, &pressured);
    let trial_key = first.next_trial_key.clone().expect("expected trial key");

    // Simulate severe regression on the next 5-heartbeat cycle -> automatic rollback!
    let mut regressed = pressured.clone();
    regressed.ema_decode_tok_s = 8.0;
    regressed.ema_ttft_ms = 1200.0;
    regressed.turns_failed = 10;
    regressed.turns_completed = 2;

    let second = tuner.evaluate_cycle_with_snapshot(10, &regressed);
    assert!(!second.accepted, "severe regression must trigger rollback");
    assert!(tuner.rollback_count() >= 1);
    assert_eq!(second.evaluated_key.as_deref(), Some(trial_key.as_str()));

    reset_tuning();
}

#[test]
fn local_microbench_probes_bge_threads_fast() {
    let m = run_local_microbenchmarks(4);
    assert!(m.best_bge_threads >= 1 && m.best_bge_threads <= 8);
    assert!(m.best_matmul_us > 0.0 && m.best_matmul_us.is_finite());
}
