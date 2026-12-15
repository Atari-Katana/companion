//! Tests for ProgressService threshold window triggering, cancellation, and failure surfacing.

use std::time::Duration;

use companion_core::{DomainEvent, EventBus};
use companion_progress::{OperationKind, ProgressService};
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

#[tokio::test]
async fn repro_iss008_cancel_respects_cancellable_false() {
    let svc = ProgressService::new(500, EventBus::new(16));
    let non_cancel = svc.start("Model warmup", OperationKind::ModelWarmup, false);
    let non_cancel_token = non_cancel.cancellation_token();
    let non_cancel_id = non_cancel.id();
    assert!(
        !svc.cancel(non_cancel_id),
        "cancel() must return false for cancellable=false operation"
    );
    assert!(
        !non_cancel_token.is_cancelled(),
        "cancellation token must not be cancelled when cancellable=false"
    );
    non_cancel.complete();
}

#[tokio::test]
async fn repro_iss008_cancelled_op_fail_avoids_spurious_operation_failure() {
    let bus = EventBus::new(16);
    let mut bus_rx = bus.subscribe();
    let svc = ProgressService::new(500, bus);
    let rx = svc.subscribe();

    let op = svc.start("Library scan", OperationKind::LibraryIngestion, true);
    let op_id = op.id();
    assert!(svc.cancel(op_id));
    op.fail("cancelled by user");

    let snap = rx.borrow().clone();
    assert!(
        snap.recent_errors.is_empty(),
        "cancelled op must not record spurious failure in recent_errors: {:?}",
        snap.recent_errors
    );
    assert!(
        bus_rx.try_recv().is_err(),
        "cancelled op must not emit spurious ProgressFailed event"
    );
}

#[tokio::test]
async fn repro_iss008_overlapping_ops_keep_window_visible_without_drop() {
    let svc = ProgressService::new(50, EventBus::default());
    let shutdown = CancellationToken::new();
    let monitor = svc.spawn_monitor(shutdown.clone());
    let rx = svc.subscribe();

    let op1 = svc.start("Op 1", OperationKind::LibraryIngestion, true);
    tokio::time::sleep(Duration::from_millis(70)).await;
    assert!(rx.borrow().should_show_window, "op1 crossed threshold");

    let op2 = svc.start("Op 2", OperationKind::ModelWarmup, true);
    tokio::time::sleep(Duration::from_millis(10)).await;
    op1.complete();

    let snap = rx.borrow().clone();
    assert!(!snap.active.is_empty(), "op2 is still active");
    assert!(
        snap.should_show_window,
        "should_show_window dropped to false while overlapping op2 is still active"
    );

    op2.complete();
    shutdown.cancel();
    monitor.await.expect("monitor exit");
}

#[tokio::test]
async fn accept_iss008_hidden_and_cancelled_ops_emit_zero_monitor_wakeups() {
    let svc = ProgressService::new(500, EventBus::default());
    let shutdown = CancellationToken::new();
    let monitor = svc.spawn_monitor(shutdown.clone());
    let mut rx = svc.subscribe();

    // Start fast op well below 500ms threshold, mark initial snapshot seen
    let op = svc.start("Hidden work", OperationKind::EngineConnection, true);
    let _ = rx.borrow_and_update();

    // Sleep 160ms (> 3 monitor ticks at 50ms); monitor must NOT wake subscribers while hidden
    tokio::time::sleep(Duration::from_millis(160)).await;
    assert!(
        !rx.has_changed().unwrap(),
        "spawn_monitor emitted spurious watch update while below visibility threshold"
    );

    // Cancel op via UI without dropping handle yet; monitor must still emit 0 updates
    let id = op.id();
    assert!(svc.cancel(id));
    let _ = rx.borrow_and_update();
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(
        !rx.has_changed().unwrap(),
        "spawn_monitor emitted spurious watch update for lingering Cancelled entry"
    );

    op.fail("cancelled");
    shutdown.cancel();
    monitor.await.expect("monitor exit");
}
