//! Pre-fix reproduction tests for Wave 4 UI & Workbench defects (`ISS-026`, `ISS-029`..`ISS-031`).
//!
//! Expected pre-fix status: FAIL against unmodified baseline `8b60b5a`.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::Utc;
use companion_core::{
    ConversationId, ConversationRecord, EngineHealthState, MessageId, MessageRecord, MessageRole,
    MessageStatus, PersonaId, PersonaRecord, QuietHoursConfig, SalienceScore, Signal, SignalId,
    SignalKind, SignalRule, SignalScope, SignalSeverity, SignalState, SourceRef, TypographyConfig,
    VerificationQa, VerificationReport, VerifyStage, VoiceMetadata,
};
use companion_emotion::EmotionInspectorState;
use companion_heartbeat::HeartbeatDiagnostics;
use companion_progress::ProgressSnapshot;
use companion_ui::markdown::{MarkdownBlock, parse_markdown_blocks};
use companion_ui::typography::loader::resolve_family_with_fallbacks;
use companion_ui::{ChatWorkspaceView, InspectorPane, UiBridge, UiCommand, UiEvent};
use gpui::{Focusable, Modifiers, Point, Size, TestAppContext, VisualTestContext, px};
use tokio::sync::{mpsc, watch};

fn make_test_bridge() -> (UiBridge, mpsc::Receiver<UiCommand>) {
    let (cmd_tx, cmd_rx) = mpsc::channel(32);
    let (_event_tx, event_rx) = mpsc::channel(32);
    let (_progress_tx, progress_rx) = watch::channel(ProgressSnapshot::default());
    let (_hb_tx, hb_rx) = watch::channel(HeartbeatDiagnostics::default());
    let typo = TypographyConfig {
        fonts_dir: std::env::temp_dir().join("companion-repro-wave4-fonts"),
        ..Default::default()
    };
    (
        UiBridge {
            cmd_tx,
            event_rx: Some(event_rx),
            progress_rx,
            heartbeat_rx: hb_rx,
            typography: typo,
        },
        cmd_rx,
    )
}

fn sample_persona(id: PersonaId, name: &str) -> PersonaRecord {
    let now = Utc::now();
    PersonaRecord {
        id,
        schema_version: 1,
        name: name.to_owned(),
        system_prompt: format!("You are {name}."),
        portrait_path: None,
        voice_config: VoiceMetadata::default(),
        baseline_pad: [0.1, 0.0, 0.1],
        decay_rate: 0.05,
        created_at: now,
        updated_at: now,
    }
}

fn sample_emotion(persona_id: PersonaId, label: &str) -> EmotionInspectorState {
    EmotionInspectorState {
        persona_id,
        pad: [0.3, 0.1, 0.2],
        basic_label: label.to_owned(),
        emoji: "🙂".to_owned(),
        compound_label: None,
        is_mixed: false,
        longing_intensity: 0.0,
        prompt_prose: format!("Feeling {label}."),
    }
}

fn sample_signal(id: SignalId) -> Signal {
    let now = Utc::now();
    Signal {
        id,
        scope: SignalScope::Global,
        kind: SignalKind::EngineHealth {
            status: "unreachable".to_owned(),
            latency_ms: None,
            error_summary: Some("timeout".to_owned()),
        },
        severity: SignalSeverity::Critical,
        state: SignalState::Active,
        salience: SalienceScore::new(0.95),
        dedup_key: "engine:health".to_owned(),
        title: "Engine Unreachable".to_owned(),
        summary: "Cannot reach Dreadnought".to_owned(),
        source_ref: SourceRef::EngineSettings,
        created_at: now,
        updated_at: now,
        expires_at: None,
        escalation_count: 0,
        inject_into_context: true,
    }
}

fn probe_dismiss_banner(
    vcx: &mut VisualTestContext,
    notified: &Arc<AtomicBool>,
    cmd_rx: &mut mpsc::Receiver<UiCommand>,
) -> bool {
    for y in [44.0_f32, 50.0, 56.0, 62.0, 68.0, 74.0] {
        notified.store(false, Ordering::SeqCst);
        vcx.simulate_click(Point::new(px(1165.0), px(y)), Modifiers::default());
        if cmd_rx.try_recv().is_ok() {
            continue;
        }
        if notified.load(Ordering::SeqCst) {
            return true;
        }
    }
    false
}

#[gpui::test]
async fn repro_iss026_composer_supports_cursor_left_delete_and_ctrl_a(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx) = make_test_bridge();
    let (view, vcx) = cx.add_window_view(|window, cx| {
        let v = ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx);
        window.focus(&v.focus_handle(cx));
        v
    });

    view.update(vcx, |view, cx| {
        view.composer_mut().set_text("helo");
        cx.notify();
    });

    vcx.simulate_keystrokes("left l");
    let after_insert = view.update(vcx, |view, _| view.composer_mut().text().to_owned());
    assert_eq!(
        after_insert, "hello",
        "ISS-026: Left + 'l' must insert at cursor before 'o'"
    );

    vcx.simulate_keystrokes("left left delete");
    let after_delete = view.update(vcx, |view, _| view.composer_mut().text().to_owned());
    assert_eq!(
        after_delete, "helo",
        "ISS-026: Delete must remove character forward of cursor"
    );

    vcx.simulate_keystrokes("ctrl-a x");
    let after_select_all = view.update(vcx, |view, _| view.composer_mut().text().to_owned());
    assert_eq!(
        after_select_all, "x",
        "ISS-026: Ctrl+A followed by typing must replace the entire draft"
    );
}

#[gpui::test]
async fn repro_iss026_submit_before_hydration_preserves_composer_draft(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, mut cmd_rx) = make_test_bridge();
    let (view, vcx) = cx.add_window_view(|window, cx| {
        let v = ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx);
        window.focus(&v.focus_handle(cx));
        v
    });

    view.update(vcx, |view, cx| {
        view.composer_mut().set_text("Important unsent prompt");
        cx.notify();
    });

    vcx.simulate_keystrokes("enter");
    assert!(
        cmd_rx.try_recv().is_err(),
        "no SendMessage should be dispatched when active_conversation is None"
    );
    let text = view.update(vcx, |view, _| view.composer_mut().text().to_owned());
    assert_eq!(
        text, "Important unsent prompt",
        "ISS-026: submitting while active_conversation == None must NOT wipe composer draft"
    );
}

#[gpui::test]
async fn repro_iss029_engine_healthy_does_not_wipe_unrelated_banner_error(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, mut cmd_rx) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));
    vcx.simulate_resize(Size::new(px(1200.0), px(800.0)));
    vcx.run_until_parked();

    let notified = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&notified);
    let _sub = vcx.update(|_, app| {
        app.observe(&view, move |_, _| {
            flag.store(true, Ordering::SeqCst);
        })
    });

    // Sanity check: banner is clickable when StreamError is set.
    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::StreamError {
            conversation_id: None,
            message_id: None,
            turn_id: None,
            final_content: None,
            final_reasoning: None,
            error: "library ingest failed".to_owned(),
        });
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(
        probe_dismiss_banner(vcx, &notified, &mut cmd_rx),
        "precheck: error banner Dismiss button must be hit before EngineStatus::Healthy"
    );
    vcx.run_until_parked();

    // Now set StreamError again and emit EngineStatus::Healthy; action banner must survive.
    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::StreamError {
            conversation_id: None,
            message_id: None,
            turn_id: None,
            final_content: None,
            final_reasoning: None,
            error: "library ingest failed".to_owned(),
        });
        view.apply_ui_event(UiEvent::EngineStatus {
            state: EngineHealthState::Healthy,
            model_id: Some("model-1".to_owned()),
            latency_ms: Some(10),
            error_summary: None,
        });
        cx.notify();
    });
    vcx.run_until_parked();

    assert!(
        probe_dismiss_banner(vcx, &notified, &mut cmd_rx),
        "ISS-029: EngineStatus::Healthy must NOT wipe unrelated action banner_error ('library ingest failed')"
    );
}

#[gpui::test]
async fn repro_iss029_emotion_update_guarded_by_persona_id(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let pid_a = PersonaId::new();
    let pid_b = PersonaId::new();

    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::PersonasUpdated {
            personas: vec![
                sample_persona(pid_a, "Alpha"),
                sample_persona(pid_b, "Beta"),
            ],
            active_persona: Box::new(sample_persona(pid_a, "Alpha")),
            emotion: sample_emotion(pid_a, "Joy"),
            fact_count: 1,
        });
        view.apply_ui_event(UiEvent::EmotionStateUpdated(sample_emotion(pid_b, "Anger")));
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert_eq!(
            view.emotion_state().map(|e| e.persona_id),
            Some(pid_a),
            "ISS-029: EmotionStateUpdated for Persona B must NOT overwrite active Persona A"
        );
    });
}

#[gpui::test]
async fn repro_iss029_hydrated_clears_per_thread_verify_and_reasoning(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let pid_a = PersonaId::new();
    let pid_b = PersonaId::new();
    let cid_a = ConversationId::new();
    let cid_b = ConversationId::new();
    let msg_a = MessageId::new();

    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Alpha".to_owned(),
            conversations: vec![ConversationRecord {
                id: cid_a,
                persona_id: pid_a,
                title: "Thread A".to_owned(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            }],
            active_conversation: cid_a,
            messages: vec![MessageRecord {
                id: msg_a,
                conversation_id: cid_a,
                persona_id: pid_a,
                role: MessageRole::Assistant,
                content: "hi".to_owned(),
                reasoning_content: Some("thought".to_owned()),
                status: MessageStatus::Completed,
                token_count: Some(4),
                created_at: Utc::now(),
            }],
        });
        view.apply_ui_event(UiEvent::VerificationProgress {
            conversation_id: cid_a,
            message_id: msg_a,
            turn_id: companion_core::TurnId::new(),
            stage: VerifyStage::CrossChecking,
        });
        view.apply_ui_event(UiEvent::VerificationReportReady {
            conversation_id: cid_a,
            message_id: msg_a,
            turn_id: None,
            report: Box::new(VerificationReport {
                message_id: msg_a,
                qa_items: vec![VerificationQa {
                    question: "q".to_owned(),
                    evidence_snippets: vec![],
                    evidence_sources: vec![],
                    independent_answer: "a".to_owned(),
                }],
                discrepancies: vec![],
                was_revised: false,
                status: Default::default(),
                claim_verdicts: vec![],
                created_at: Utc::now(),
            }),
        });
        view.toggle_reasoning(msg_a);
        view.toggle_verification_panel(msg_a);
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Beta".to_owned(),
            conversations: vec![ConversationRecord {
                id: cid_b,
                persona_id: pid_b,
                title: "Thread B".to_owned(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            }],
            active_conversation: cid_b,
            messages: vec![],
        });
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert!(
            view.verification_report(msg_a).is_none(),
            "ISS-029: Hydrated must clear stale verify_reports from prior thread"
        );
        assert!(
            !view.is_reasoning_expanded(msg_a),
            "ISS-029: Hydrated must clear stale expanded_reasoning"
        );
        assert!(
            !view.is_verification_expanded(msg_a),
            "ISS-029: Hydrated must clear stale expanded_verifications"
        );
    });
}

#[gpui::test]
async fn repro_iss029_opening_signals_clears_toast_signal(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));
    let b1 = sample_signal(SignalId::new());

    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::SignalsUpdated {
            signals: vec![b1.clone()],
            rules: vec![SignalRule::default_for_kind("engine_health")],
            quiet_config: QuietHoursConfig::default(),
            toast_signal: Some(Box::new(b1)),
        });
        assert!(view.toast_signal().is_some());
        view.set_inspector(Some(InspectorPane::Signals));
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert!(
            view.toast_signal().is_none(),
            "ISS-029: opening InspectorPane::Signals must clear transient toast_signal"
        );
    });
}

#[test]
fn repro_iss030_markdown_tables_preserve_structure() {
    let table_blocks = parse_markdown_blocks("| Name | Value |\n|---|---|\n| Foo | 42 |");
    assert!(
        !matches!(table_blocks.as_slice(), [MarkdownBlock::Paragraph(s)] if s == "NameValueFoo42"),
        "ISS-030: markdown table must not mash cells into 'NameValueFoo42': {table_blocks:?}"
    );
}

#[test]
fn repro_iss030_markdown_nested_list_and_blockquote_preserve_blocks() {
    let quote_blocks = parse_markdown_blocks("> para 1\n>\n> para 2");
    assert!(
        !matches!(quote_blocks.as_slice(), [MarkdownBlock::BlockQuote(s)] if s == "para 1para 2"),
        "ISS-030: multi-paragraph blockquote must preserve paragraph break, got: {quote_blocks:?}"
    );

    let nested_blocks = parse_markdown_blocks("- outer\n  ```rust\n  let x = 1;\n  ```\n  - inner");
    assert!(
        !matches!(nested_blocks.first(), Some(MarkdownBlock::Paragraph(s)) if s == "outer"),
        "ISS-030: list item with inner code block must not degrade 'outer' to Paragraph: {nested_blocks:?}"
    );
}

#[test]
fn repro_iss030_markdown_links_and_ordered_lists_preserve_urls_and_numbers() {
    let link_blocks = parse_markdown_blocks("[Click here](https://example.com)");
    let link_debug = format!("{link_blocks:?}");
    assert!(
        link_debug.contains("https://example.com"),
        "ISS-030: markdown link must expose URL rather than dropping it: {link_blocks:?}"
    );

    let ordered_blocks = parse_markdown_blocks("1. First\n2. Second");
    assert_eq!(
        ordered_blocks,
        vec![
            MarkdownBlock::OrderedListItem {
                index: 1,
                depth: 0,
                text: "First".to_owned(),
            },
            MarkdownBlock::OrderedListItem {
                index: 2,
                depth: 0,
                text: "Second".to_owned(),
            },
        ],
        "ISS-030: ordered list must preserve numbering '1.'/'2.'"
    );
}

#[test]
fn repro_iss031_typography_family_matching_is_case_insensitive() {
    let available: HashSet<String> = ["Inter".to_owned(), "JetBrains Mono".to_owned()]
        .into_iter()
        .collect();
    let (chosen, warn) = resolve_family_with_fallbacks("inter", &[], &available);
    assert_eq!(
        chosen.as_deref(),
        Some("Inter"),
        "ISS-031: family matching must match 'inter' -> 'Inter' case-insensitively (warn={warn:?})"
    );
    assert!(warn.is_none());
}
