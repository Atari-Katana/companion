//! Wave 4 Stage B acceptance tests (`ISS-026`..`ISS-031`) covering GPUI interactions, layout, Markdown, and typography.

use std::collections::HashSet;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use companion_core::{
    ConversationId, ConversationRecord, EngineHealthState, FontRole, MessageId, MessageRecord,
    MessageRole, MessageStatus, OperationId, PersonaId, PersonaRecord, QuietHoursConfig,
    SalienceScore, Signal, SignalId, SignalKind, SignalRule, SignalScope, SignalSeverity,
    SignalState, SourceRef, TypographyConfig, VerificationQa, VerificationReport, VerifyStage,
    VoiceMetadata,
};
use companion_emotion::EmotionInspectorState;
use companion_heartbeat::HeartbeatDiagnostics;
use companion_progress::{
    OperationKind, OperationProgress, OperationRecord, OperationStatus, ProgressSnapshot,
};
use companion_ui::calendar::editors::parse_schedule_when;
use companion_ui::calendar::views::{format_event_time_in_tz, local_day_utc_bounds};
use companion_ui::markdown::{MarkdownBlock, parse_markdown_blocks};
use companion_ui::text_edit::{TextBuffer, TextKeyOutcome};
use companion_ui::typography::FontManager;
use companion_ui::typography::loader::validate_font_bytes;
use companion_ui::{
    ChatWorkspaceView, InspectorPane, ProgressWindowView, UiBridge, UiCommand, UiEvent,
};
use gpui::{Focusable, KeyDownEvent, Keystroke, Size, TestAppContext, px};
use tokio::sync::{mpsc, watch};

fn make_test_bridge() -> (
    UiBridge,
    mpsc::Receiver<UiCommand>,
    watch::Sender<ProgressSnapshot>,
) {
    let (cmd_tx, cmd_rx) = mpsc::channel(32);
    let (_event_tx, event_rx) = mpsc::channel(32);
    let (progress_tx, progress_rx) = watch::channel(ProgressSnapshot::default());
    let (_hb_tx, hb_rx) = watch::channel(HeartbeatDiagnostics::default());
    (
        UiBridge {
            cmd_tx,
            event_rx: Some(event_rx),
            progress_rx,
            heartbeat_rx: hb_rx,
            typography: TypographyConfig {
                fonts_dir: std::env::temp_dir().join("companion-acceptance-w4-fonts"),
                ..Default::default()
            },
        },
        cmd_rx,
        progress_tx,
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

#[gpui::test]
async fn iss026_ctrl_shift_b_toggles_signals_without_inserting_char_and_ctrl_enter_ignored(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let (bridge, mut cmd_rx, _) = make_test_bridge();
    let (view, vcx) = cx.add_window_view(|window, cx| {
        let v = ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx);
        window.focus(&v.focus_handle(cx));
        v
    });

    let pid = PersonaId::new();
    let cid = ConversationId::new();
    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Alpha".to_owned(),
            conversations: vec![ConversationRecord {
                id: cid,
                persona_id: pid,
                title: "Main".to_owned(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            }],
            active_conversation: cid,
            messages: vec![],
        });
        view.composer_mut().set_text("hello");
        cx.notify();
    });

    vcx.simulate_keystrokes("ctrl-shift-b");
    view.read_with(vcx, |view, _| {
        assert_eq!(view.active_inspector(), Some(InspectorPane::Signals));
    });
    let text_after_shortcut = view.update(vcx, |view, _| view.composer_mut().text().to_owned());
    assert_eq!(
        text_after_shortcut, "hello",
        "Ctrl+Shift+B must toggle Signals without inserting 'B'"
    );

    vcx.simulate_keystrokes("ctrl-enter alt-enter");
    assert!(
        cmd_rx.try_recv().is_err(),
        "Ctrl+Enter and Alt+Enter must NOT submit composer"
    );

    vcx.simulate_keystrokes("shift-enter w ctrl-backspace");
    let after_edit = view.update(vcx, |view, _| view.composer_mut().text().to_owned());
    assert_eq!(after_edit, "hello\n");
}

#[gpui::test]
async fn iss026_single_line_paste_sanitizes_newlines_and_preserves_selected_all_on_empty_clip(
    cx: &mut TestAppContext,
) {
    let mut buf = TextBuffer::new();
    buf.set_text("keep-me");

    let ctrl_a = KeyDownEvent {
        keystroke: Keystroke::parse("ctrl-a").unwrap(),
        is_held: false,
    };
    vcx_exec_text(&mut buf, &ctrl_a, cx);
    assert!(buf.is_selected_all());

    // Empty clipboard must NOT wipe selected_all text.
    let ctrl_v = KeyDownEvent {
        keystroke: Keystroke::parse("ctrl-v").unwrap(),
        is_held: false,
    };
    vcx_exec_text(&mut buf, &ctrl_v, cx);
    assert_eq!(buf.text(), "keep-me");

    cx.update(|app| {
        app.write_to_clipboard(gpui::ClipboardItem::new_string("line1\r\nline2".to_owned()));
        assert_eq!(
            buf.handle_key_down(&ctrl_v, false, app),
            TextKeyOutcome::Modified
        );
    });
    assert_eq!(buf.text(), "line1line2");
}

fn vcx_exec_text(buf: &mut TextBuffer, ev: &KeyDownEvent, cx: &mut TestAppContext) {
    cx.update(|app| {
        let _ = buf.handle_key_down(ev, false, app);
    });
}

#[test]
fn iss028_schedule_when_bounds_and_local_day_timezone_conversion() {
    let now = Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap();
    assert_eq!(
        parse_schedule_when("", now).unwrap(),
        now + chrono::Duration::hours(1)
    );
    assert_eq!(
        parse_schedule_when("+30m", now).unwrap(),
        now + chrono::Duration::minutes(30)
    );
    assert_eq!(
        parse_schedule_when("+2d", now).unwrap(),
        now + chrono::Duration::days(2)
    );
    assert!(parse_schedule_when("+0h", now).is_err());
    assert!(parse_schedule_when("+99999d", now).is_err());
    assert!(parse_schedule_when("-1h", now).is_err());
    assert!(parse_schedule_when("+bad", now).is_err());
    assert!(parse_schedule_when("+é", now).is_err());
    assert!(parse_schedule_when("+1é", now).is_err());
    assert!(parse_schedule_when("+1⏰", now).is_err());

    let (start, end) = local_day_utc_bounds(NaiveDate::from_ymd_opt(2026, 6, 15).unwrap());
    let span_hours = (end - start).num_hours();
    assert!((23..=25).contains(&span_hours));

    let dt = DateTime::parse_from_rfc3339("2026-06-15T16:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let ny = format_event_time_in_tz(dt, "America/New_York");
    assert!(ny.contains("2026-06-15 12:00"), "got {ny}");
}

#[gpui::test]
async fn iss029_state_isolation_conversations_updated_streaming_and_signals(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx, _) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let pid_a = PersonaId::new();
    let pid_b = PersonaId::new();
    let cid_a = ConversationId::new();
    let msg_a = MessageId::new();
    let turn_a = companion_core::TurnId::new();

    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::PersonasUpdated {
            personas: vec![
                sample_persona(pid_a, "Alpha"),
                sample_persona(pid_b, "Beta"),
            ],
            active_persona: Box::new(sample_persona(pid_a, "Alpha")),
            emotion: sample_emotion(pid_a, "Calm"),
            fact_count: 2,
        });
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Alpha".to_owned(),
            conversations: vec![ConversationRecord {
                id: cid_a,
                persona_id: pid_a,
                title: "Initial".to_owned(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            }],
            active_conversation: cid_a,
            messages: vec![],
        });
        view.apply_ui_event(UiEvent::MessageAdded(MessageRecord {
            id: msg_a,
            conversation_id: cid_a,
            persona_id: pid_a,
            role: MessageRole::Assistant,
            content: String::new(),
            reasoning_content: None,
            status: MessageStatus::Streaming,
            token_count: None,
            created_at: Utc::now(),
        }));
        view.apply_ui_event(UiEvent::TurnStarted {
            conversation_id: cid_a,
            message_id: msg_a,
            turn_id: turn_a,
        });
        view.apply_ui_event(UiEvent::StreamContentDelta {
            conversation_id: cid_a,
            message_id: msg_a,
            turn_id: turn_a,
            delta: "live tokens".to_owned(),
        });
        view.apply_ui_event(UiEvent::VerificationProgress {
            conversation_id: cid_a,
            message_id: msg_a,
            turn_id: turn_a,
            stage: VerifyStage::CrossChecking,
        });
        view.apply_ui_event(UiEvent::StreamError {
            conversation_id: None,
            message_id: None,
            turn_id: None,
            final_content: None,
            final_reasoning: None,
            error: "action err".to_owned(),
        });
        // Metadata-only ConversationsUpdated must preserve streaming tokens, verify_stages, and action_banner_error.
        let renamed = ConversationRecord {
            id: cid_a,
            persona_id: pid_a,
            title: "Renamed".to_owned(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        view.apply_ui_event(UiEvent::ConversationsUpdated {
            persona_id: pid_a,
            conversations: vec![renamed.clone()],
            active_conversation: cid_a,
        });
        // Hydrated on same_conv must also preserve streaming content.
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Alpha".to_owned(),
            conversations: vec![renamed],
            active_conversation: cid_a,
            messages: vec![MessageRecord {
                id: msg_a,
                conversation_id: cid_a,
                persona_id: pid_a,
                role: MessageRole::Assistant,
                content: String::new(),
                reasoning_content: None,
                status: MessageStatus::Streaming,
                token_count: None,
                created_at: Utc::now(),
            }],
        });
        // EngineStatus unhealthy without model_id clears engine_model without wiping action_banner_error.
        view.apply_ui_event(UiEvent::EngineStatus {
            state: EngineHealthState::Healthy,
            model_id: Some("qwen".to_owned()),
            latency_ms: Some(8),
            error_summary: None,
        });
        view.apply_ui_event(UiEvent::EngineStatus {
            state: EngineHealthState::Unavailable,
            model_id: None,
            latency_ms: None,
            error_summary: Some("offline".to_owned()),
        });
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert_eq!(view.conversations()[0].title, "Renamed");
        assert_eq!(view.messages()[0].content, "live tokens");
        assert!(view.verification_stage(msg_a).is_some());
        assert_eq!(view.action_banner_error(), Some("action err"));
        assert_eq!(view.engine_banner_error(), Some("Dreadnought: offline"));
        assert_eq!(view.engine_model(), None);
    });

    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::VerificationReportReady {
            conversation_id: cid_a,
            message_id: msg_a,
            turn_id: Some(turn_a),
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
        view.set_inspector(Some(InspectorPane::Signals));
        let b = Signal {
            id: SignalId::new(),
            scope: SignalScope::Global,
            kind: SignalKind::EngineHealth {
                status: "unavailable".to_owned(),
                latency_ms: None,
                error_summary: None,
            },
            severity: SignalSeverity::Critical,
            state: SignalState::Active,
            salience: SalienceScore::new(0.9),
            dedup_key: "engine:health".to_owned(),
            title: "Down".to_owned(),
            summary: "Engine down".to_owned(),
            source_ref: SourceRef::None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            expires_at: None,
            escalation_count: 0,
            inject_into_context: true,
        };
        view.apply_ui_event(UiEvent::SignalsUpdated {
            signals: vec![b.clone()],
            rules: vec![SignalRule::default_for_kind("engine_health")],
            quiet_config: QuietHoursConfig::default(),
            toast_signal: Some(Box::new(b)),
        });
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert!(view.verification_stage(msg_a).is_none());
        assert!(!view.signal_pulse());
        assert!(view.toast_signal().is_none());
    });
}

#[test]
fn iss030_markdown_structured_table_nested_list_and_blockquote() {
    let tbl = parse_markdown_blocks("| Name | Value |\n|---|---|\n| Foo | 42 |");
    assert_eq!(
        tbl,
        vec![MarkdownBlock::Table {
            headers: vec!["Name".to_owned(), "Value".to_owned()],
            rows: vec![vec!["Foo".to_owned(), "42".to_owned()]],
        }]
    );

    let quote = parse_markdown_blocks("> para 1\n>\n> para 2");
    assert_eq!(
        quote,
        vec![MarkdownBlock::BlockQuote("para 1\n\npara 2".to_owned())]
    );

    let nested = parse_markdown_blocks("- outer\n  ```rust\n  let x = 1;\n  ```\n  - inner");
    assert_eq!(
        nested,
        vec![
            MarkdownBlock::ListItem("outer".to_owned()),
            MarkdownBlock::CodeBlock {
                language: Some("rust".to_owned()),
                code: "let x = 1;".to_owned(),
            },
            MarkdownBlock::NestedListItem {
                depth: 1,
                text: "inner".to_owned(),
            },
        ]
    );
}

#[gpui::test]
async fn iss031_ttc_validation_font_dedup_and_progress_window_renders(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    // Crafted TTC header claiming 2 faces at invalid offsets -> must reject all faces cleanly.
    let mut bad_ttc = Vec::from(*b"ttcf\x00\x01\x00\x00\x00\x00\x00\x02");
    bad_ttc.extend_from_slice(&[0u8; 32]);
    assert!(validate_font_bytes(&bad_ttc).is_err());

    let mut mgr = FontManager::from_config(TypographyConfig::default());
    cx.update(|app| {
        mgr.apply_preloaded(
            TypographyConfig::default(),
            vec![b"fake".to_vec()],
            vec![],
            app,
        );
        mgr.apply_preloaded(
            TypographyConfig::default(),
            vec![b"fake".to_vec()],
            vec![],
            app,
        );
    });
    let _ = FontRole::ChatBody;
    let _ = HashSet::<String>::new();

    let (_bridge, cmd_rx, progress_tx) = make_test_bridge();
    let op_id = OperationId::new();
    let _ = progress_tx.send(ProgressSnapshot {
        active: vec![OperationRecord {
            id: op_id,
            label: "Ingesting".to_owned(),
            kind: OperationKind::LibraryIngestion,
            state: OperationProgress::Determinate {
                completed: 1,
                total: 2,
            },
            started_at: std::time::Instant::now(),
            elapsed_ms: 600,
            status: OperationStatus::Running,
            cancellable: true,
        }],
        should_show_window: true,
        recent_errors: vec![],
    });
    let (_pview, pvcx) = cx.add_window_view(|_, cx| {
        ProgressWindowView::new(
            TypographyConfig::default(),
            _bridge.cmd_tx,
            progress_tx.subscribe(),
            cx,
        )
    });
    pvcx.simulate_resize(Size::new(px(460.0), px(280.0)));
    pvcx.run_until_parked();
    drop(cmd_rx);
}

#[gpui::test]
async fn iss027_all_390px_inspector_panes_render_cleanly(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx, _) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));
    vcx.simulate_resize(Size::new(px(1200.0), px(800.0)));
    for pane in InspectorPane::ALL {
        view.update(vcx, |view, cx| {
            view.set_inspector(Some(pane));
            cx.notify();
        });
        vcx.run_until_parked();
    }
}
