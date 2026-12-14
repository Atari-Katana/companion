//! Tests for ProgressService threshold window triggering, cancellation, and failure surfacing.

use std::time::Duration;

use dreadnought_core::{DomainEvent, EventBus};
use dreadnought_progress::{OperationKind, ProgressService};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn fast_operation_never_shows_window_and_slow_operation_auto_closes() {
    let bus = EventBus::new(16);
    let svc = ProgressService::new(60, bus);
    let shutdown = CancellationToken::new();
    let monitor = svc.spawn_monitor(shutdown.clone());
    let rx = svc.subscribe();

    // Fast op completes before 60ms threshold
    let fast = svc.start("Fast check", OperationKind::EngineConnection, true);
    tokio::time::sleep(Duration::from_millis(10)).await;
    fast.complete();
    assert!(!rx.borrow().should_show_window);

    // Slow op crosses 60ms threshold
    let slow = svc.start("Slow ingest", OperationKind::LibraryIngestion, true);
    slow.set_progress(1, 4);
    tokio::time::sleep(Duration::from_millis(130)).await;
    {
        let snap = rx.borrow();
        assert!(snap.should_show_window);
        assert_eq!(snap.active.len(), 1);
    }
    slow.complete();
    assert!(!rx.borrow().should_show_window);
    assert!(rx.borrow().active.is_empty());

    shutdown.cancel();
    monitor.await.expect("monitor clean exit");
}

#[tokio::test]
async fn failure_closes_window_and_emits_exact_error() {
    let bus = EventBus::new(16);
    let mut bus_rx = bus.subscribe();
    let svc = ProgressService::new(20, bus);
    let shutdown = CancellationToken::new();
    let monitor = svc.spawn_monitor(shutdown.clone());
    let rx = svc.subscribe();

    let op = svc.start("Warmup", OperationKind::ModelWarmup, true);
    let op_id = op.id();
    tokio::time::sleep(Duration::from_millis(75)).await;
    assert!(rx.borrow().should_show_window);

    op.fail("connection refused on 127.0.0.1:1234");
    {
        let snap = rx.borrow();
        assert!(!snap.should_show_window);
        assert_eq!(snap.recent_errors.len(), 1);
        assert_eq!(snap.recent_errors[0].id, op_id);
        assert_eq!(
            snap.recent_errors[0].error,
            "connection refused on 127.0.0.1:1234"
        );
    }

    let ev = bus_rx.try_recv().expect("event emitted");
    assert!(
        matches!(ev, DomainEvent::ProgressFailed { operation_id, .. } if operation_id == op_id)
    );

    svc.dismiss_error(op_id);
    assert!(rx.borrow().recent_errors.is_empty());

    shutdown.cancel();
    monitor.await.expect("monitor exit");
}

#[tokio::test]
async fn ui_cancel_triggers_operation_token() {
    let svc = ProgressService::new(500, EventBus::default());
    let op = svc.start("Cancellable", OperationKind::BulkOperation, true);
    let token = op.cancellation_token();
    let id = op.id();

    assert!(!token.is_cancelled());
    assert!(svc.cancel(id));
    assert!(token.is_cancelled());
}
