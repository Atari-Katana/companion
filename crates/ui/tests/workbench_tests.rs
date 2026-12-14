//! GPUI workbench layout and Victorian Parchment theme-token tests.

use chrono::Utc;
use companion_core::{
    ConversationId, ConversationRecord, EngineHealthState, PersonaId, TypographyConfig,
};
use companion_heartbeat::HeartbeatDiagnostics;
use companion_progress::ProgressSnapshot;
use companion_ui::theme::{
    HEX_AGED_CREAM_PARCHMENT, HEX_ANTIQUE_BRASS, HEX_ANTIQUE_IVORY, HEX_BURNISHED_BRONZE,
    HEX_DEEP_SEPIA_CHARCOAL, HEX_FADED_INK, HEX_WARM_VELLUM, HEX_WEATHERED_TAUPE, ThemeColors,
};
use companion_ui::{ChatWorkspaceView, InspectorPane, ThemeMode, UiBridge, UiEvent};
use gpui::{Hsla, TestAppContext, rgb};
use tokio::sync::{mpsc, watch};

fn make_test_bridge() -> UiBridge {
    let (cmd_tx, _cmd_rx) = mpsc::channel(32);
    let (_event_tx, event_rx) = mpsc::channel(32);
    let (_progress_tx, progress_rx) = watch::channel(ProgressSnapshot::default());
    let (_hb_tx, hb_rx) = watch::channel(HeartbeatDiagnostics::default());
    let typo = TypographyConfig {
        fonts_dir: std::env::temp_dir().join("companion-workbench-test-fonts"),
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

#[test]
fn victorian_parchment_tokens_match_specification() {
    let palette = ThemeColors::for_mode(ThemeMode::VictorianParchment);
    assert_eq!(palette.bg_canvas, Hsla::from(rgb(HEX_AGED_CREAM_PARCHMENT)));
    assert_eq!(palette.bg_panel, Hsla::from(rgb(HEX_WARM_VELLUM)));
    assert_eq!(palette.bg_card, Hsla::from(rgb(HEX_WARM_VELLUM)));
    assert_eq!(palette.bg_rail, Hsla::from(rgb(HEX_WARM_VELLUM)));
    assert_eq!(palette.bg_user, Hsla::from(rgb(HEX_WARM_VELLUM)));
    assert_eq!(palette.bg_sheet, Hsla::from(rgb(HEX_ANTIQUE_IVORY)));
    assert_eq!(palette.text_on_accent, Hsla::from(rgb(HEX_ANTIQUE_IVORY)));
    assert_eq!(
        palette.text_primary,
        Hsla::from(rgb(HEX_DEEP_SEPIA_CHARCOAL))
    );
    assert_eq!(
        palette.text_on_code,
        Hsla::from(rgb(HEX_DEEP_SEPIA_CHARCOAL))
    );
    assert_eq!(palette.text_muted, Hsla::from(rgb(HEX_FADED_INK)));
    assert_eq!(palette.accent, Hsla::from(rgb(HEX_BURNISHED_BRONZE)));
    assert_eq!(palette.border_strong, Hsla::from(rgb(HEX_BURNISHED_BRONZE)));
    assert_eq!(palette.accent_secondary, Hsla::from(rgb(HEX_ANTIQUE_BRASS)));
    assert_eq!(palette.border, Hsla::from(rgb(HEX_WEATHERED_TAUPE)));
    assert!((palette.shadow.a - 0.12).abs() < 0.01);
}

#[gpui::test]
async fn workbench_uses_victorian_parchment_and_single_slot_inspector(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let bridge = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let pid = PersonaId::new();
    let cid = ConversationId::new();

    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Companion".to_owned(),
            conversations: vec![ConversationRecord {
                id: cid,
                persona_id: pid,
                title: "Editorial Review".to_owned(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            }],
            active_conversation: cid,
            messages: Vec::new(),
        });
        view.apply_ui_event(UiEvent::EngineStatus {
            state: EngineHealthState::Healthy,
            model_id: Some("Qwen3.5-9B-nvfp4".to_owned()),
            latency_ms: Some(12),
            error_summary: None,
        });
        assert_eq!(view.theme_mode(), ThemeMode::VictorianParchment);
        assert_eq!(view.active_inspector(), None);

        view.toggle_inspector(InspectorPane::Threads);
        assert_eq!(view.active_inspector(), Some(InspectorPane::Threads));
        assert!(!view.show_beacons());

        // Switching to Beacons replaces Threads in the single right-hand slot.
        view.toggle_inspector(InspectorPane::Beacons);
        assert_eq!(view.active_inspector(), Some(InspectorPane::Beacons));
        assert!(view.show_beacons());

        // Re-toggling the active pane closes the inspector cleanly.
        view.toggle_inspector(InspectorPane::Beacons);
        assert_eq!(view.active_inspector(), None);
        assert!(!view.show_beacons());
        cx.notify();
    });
}
