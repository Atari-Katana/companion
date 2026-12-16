//! Wave 5 boundary tests for `SignalsCreateTool` and `SignalsSnoozeTool` (`ISS-032`).

use companion_agents::tools::signals::{
    SignalsCreateArgs, SignalsCreateTool, SignalsSnoozeArgs, SignalsSnoozeTool,
};
use companion_core::{EventBus, PersonaId, QuietHoursConfig, VoiceMetadata};
use companion_signals::SignalService;
use companion_storage::{Database, PersonaRepository};
use rig_core::tool::{Tool, ToolContext, ToolErrorKind};

async fn setup_signal_tools() -> (PersonaId, SignalService) {
    let db = Database::open_in_memory().await.expect("db");
    let p_repo = PersonaRepository::new(db.clone());
    let persona_id = p_repo
        .create_persona(
            "Test".into(),
            "Sys".into(),
            None,
            VoiceMetadata::default(),
            [0.0; 3],
            0.05,
        )
        .await
        .expect("persona")
        .id;
    let signals = SignalService::new(&db, EventBus::new(16), QuietHoursConfig::default());
    (persona_id, signals)
}

#[tokio::test]
async fn repro_iss032_signals_create_tool_rejects_out_of_range_expiry() {
    let (persona_id, signals) = setup_signal_tools().await;
    let tool = SignalsCreateTool::new(persona_id, signals);
    let mut cx = ToolContext::default();

    for bad in [0_i64, -10, 525_601, i64::MAX] {
        let err = tool
            .call(
                &mut cx,
                SignalsCreateArgs {
                    title: "Bounds Check".into(),
                    summary: "Expiry must be rejected cleanly".into(),
                    severity: None,
                    expires_in_minutes: Some(bad),
                },
            )
            .await
            .expect_err("out-of-range expires_in_minutes must be rejected");
        assert_eq!(
            err.kind(),
            ToolErrorKind::InvalidArgs,
            "expected InvalidArgs for {bad}, got {err:?}"
        );
    }

    let ok_out = tool
        .call(
            &mut cx,
            SignalsCreateArgs {
                title: "Max Valid".into(),
                summary: "One-year expiry is allowed".into(),
                severity: Some("advisory".into()),
                expires_in_minutes: Some(525_600),
            },
        )
        .await
        .expect("525_600 minutes must be accepted");
    assert!(ok_out.created);
    assert!(ok_out.id.is_some());
}

#[tokio::test]
async fn repro_iss032_signals_snooze_tool_clamps_huge_duration_without_panic() {
    let (persona_id, signals) = setup_signal_tools().await;
    let create_tool = SignalsCreateTool::new(persona_id, signals.clone());
    let snooze_tool = SignalsSnoozeTool::with_persona(persona_id, signals);
    let mut cx = ToolContext::default();

    let created = create_tool
        .call(
            &mut cx,
            SignalsCreateArgs {
                title: "Snooze Target".into(),
                summary: "Created for snooze test".into(),
                severity: None,
                expires_in_minutes: None,
            },
        )
        .await
        .expect("create");
    let signal_id = created.id.expect("id");

    let snoozed = snooze_tool
        .call(
            &mut cx,
            SignalsSnoozeArgs {
                signal_id,
                duration_minutes: i64::MAX,
            },
        )
        .await
        .expect("huge snooze duration must clamp cleanly without panic");
    assert_eq!(snoozed.state, "snoozed");
}
