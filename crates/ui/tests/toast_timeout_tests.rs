//! GPUI tests for transient Attention Beacon toast timeout and generation safety.

use std::time::Duration;

use chrono::Utc;
use companion_core::{
    Beacon, BeaconId, BeaconKind, BeaconScope, BeaconSeverity, BeaconState, QuietHoursConfig,
    SalienceScore, SourceRef, TypographyConfig,
};
use companion_heartbeat::HeartbeatDiagnostics;
use companion_progress::ProgressSnapshot;
use companion_ui::{ChatWorkspaceView, InspectorPane, UiBridge, UiEvent};
use gpui::TestAppContext;
use tokio::sync::{mpsc, watch};

fn make_test_bridge() -> UiBridge {
    let (cmd_tx, _cmd_rx) = mpsc::channel(32);
    let (_event_tx, event_rx) = mpsc::channel(32);
    let (_progress_tx, progress_rx) = watch::channel(ProgressSnapshot::default());
    let (_hb_tx, hb_rx) = watch::channel(HeartbeatDiagnostics::default());
    let typo = TypographyConfig {
        fonts_dir: std::env::temp_dir().join("companion-toast-timeout-test-fonts"),
        ..Default::default()
    };
    UiBridge {
        cmd_tx,
        event_rx: Some(event_rx),
        progress_rx,
        heartbeat_rx: hb_rx,
        typography: typo,
    }
}

fn sample_critical_beacon(title: &str) -> Beacon {
    let now = Utc::now();
    Beacon {
        id: BeaconId::new(),
        scope: BeaconScope::Global,
        kind: BeaconKind::EngineHealth {
            status: "degraded".to_owned(),
            latency_ms: Some(250),
            error_summary: Some("test alert".to_owned()),
        },
        severity: BeaconSeverity::Critical,
        state: BeaconState::Active,
        salience: SalienceScore::new(0.95),
        dedup_key: format!("test:{title}"),
        title: title.to_owned(),
        summary: format!("Summary for {title}"),
        source_ref: SourceRef::None,
        created_at: now,
        updated_at: now,
        expires_at: None,
        escalation_count: 0,
        inject_into_context: true,
    }
}

#[gpui::test]
async fn toast_generation_increments_on_arrival_dismiss_and_inspector_open(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let bridge = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let b1 = sample_critical_beacon("First");
    let b2 = sample_critical_beacon("Second");

    view.update(vcx, |view, _| {
        assert_eq!(view.toast_generation(), 0);
        assert!(view.toast_beacon().is_none());

        view.apply_ui_event(UiEvent::BeaconsUpdated {
            beacons: vec![b1.clone()],
            rules: vec![],
            quiet_config: QuietHoursConfig::default(),
            toast_beacon: Some(Box::new(b1.clone())),
        });
        assert_eq!(view.toast_generation(), 1);
        assert_eq!(view.toast_beacon().map(|b| b.id), Some(b1.id));

        view.dismiss_toast();
        assert!(view.toast_beacon().is_none());
        assert_eq!(view.toast_generation(), 2);

        // Dismissing when no toast is active is a no-op.
        view.dismiss_toast();
        assert_eq!(view.toast_generation(), 2);

        view.apply_ui_event(UiEvent::BeaconsUpdated {
            beacons: vec![b2.clone()],
            rules: vec![],
            quiet_config: QuietHoursConfig::default(),
            toast_beacon: Some(Box::new(b2.clone())),
        });
        assert_eq!(view.toast_generation(), 3);
        assert_eq!(view.toast_beacon().map(|b| b.id), Some(b2.id));

        view.set_inspector(Some(InspectorPane::Beacons));
        assert!(view.toast_beacon().is_none());
        assert_eq!(view.toast_generation(), 4);
    });
}

#[gpui::test]
async fn stale_generation_does_not_dismiss_replacement_toast(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let bridge = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let b1 = sample_critical_beacon("Older");
    let b2 = sample_critical_beacon("Newer");

    view.update(vcx, |view, _| {
        view.apply_ui_event(UiEvent::BeaconsUpdated {
            beacons: vec![b1.clone()],
            rules: vec![],
            quiet_config: QuietHoursConfig::default(),
            toast_beacon: Some(Box::new(b1)),
        });
        let old_gen = view.toast_generation();

        view.apply_ui_event(UiEvent::BeaconsUpdated {
            beacons: vec![b2.clone()],
            rules: vec![],
            quiet_config: QuietHoursConfig::default(),
            toast_beacon: Some(Box::new(b2.clone())),
        });
        let current_gen = view.toast_generation();
        assert_ne!(old_gen, current_gen);

        assert!(!view.dismiss_toast_if_generation(old_gen));
        assert_eq!(view.toast_beacon().map(|b| b.id), Some(b2.id));
        assert_eq!(view.toast_generation(), current_gen);

        assert!(view.dismiss_toast_if_generation(current_gen));
        assert!(view.toast_beacon().is_none());
        assert_eq!(view.toast_generation(), current_gen + 1);
        assert!(!view.dismiss_toast_if_generation(current_gen + 1));
    });
}

#[gpui::test]
async fn apply_ui_event_in_cx_auto_dismisses_toast_after_timeout(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let bridge = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let b1 = sample_critical_beacon("AutoDismiss");
    let quiet = QuietHoursConfig {
        toast_timeout_secs: 1,
        ..Default::default()
    };

    let gen1 = view.update(vcx, |view, cx| {
        view.apply_ui_event_in_cx(
            UiEvent::BeaconsUpdated {
                beacons: vec![b1.clone()],
                rules: vec![],
                quiet_config: quiet,
                toast_beacon: Some(Box::new(b1)),
            },
            cx,
        );
        assert!(view.toast_beacon().is_some());
        view.toast_generation()
    });

    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();

    view.read_with(vcx, |view, _| {
        assert!(view.toast_beacon().is_none());
        assert_eq!(view.toast_generation(), gen1 + 1);
    });
}

#[gpui::test]
async fn auto_dismiss_timer_preserves_newer_replacement_toast(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let bridge = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let b1 = sample_critical_beacon("FirstTimed");
    let b2 = sample_critical_beacon("SecondTimed");

    view.update(vcx, |view, cx| {
        view.apply_ui_event_in_cx(
            UiEvent::BeaconsUpdated {
                beacons: vec![b1.clone()],
                rules: vec![],
                quiet_config: QuietHoursConfig {
                    toast_timeout_secs: 2,
                    ..Default::default()
                },
                toast_beacon: Some(Box::new(b1)),
            },
            cx,
        );
    });

    vcx.executor().advance_clock(Duration::from_secs(1));
    vcx.run_until_parked();

    view.update(vcx, |view, cx| {
        view.apply_ui_event_in_cx(
            UiEvent::BeaconsUpdated {
                beacons: vec![b2.clone()],
                rules: vec![],
                quiet_config: QuietHoursConfig {
                    toast_timeout_secs: 5,
                    ..Default::default()
                },
                toast_beacon: Some(Box::new(b2.clone())),
            },
            cx,
        );
    });

    // Old 2s timer expires at t=2s (now t=3s), but replacement toast has 5s timeout (until t=6s).
    vcx.executor().advance_clock(Duration::from_secs(2));
    vcx.run_until_parked();

    view.read_with(vcx, |view, _| {
        assert_eq!(view.toast_beacon().map(|b| b.id), Some(b2.id));
    });

    // Now advance past t=6s so the replacement toast timer fires.
    vcx.executor().advance_clock(Duration::from_secs(4));
    vcx.run_until_parked();

    view.read_with(vcx, |view, _| {
        assert!(view.toast_beacon().is_none());
    });
}
