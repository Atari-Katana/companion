//! GPUI view tests using `#[gpui::test]` verifying streaming, reasoning separation, and cancellation.

use chrono::Utc;
use companion_core::{
    Beacon, BeaconId, BeaconKind, BeaconRule, BeaconScope, BeaconSeverity, BeaconState,
    CalendarEvent, ConversationId, ConversationRecord, DiscrepancySeverity, EventBus, EventId,
    EventStatus, LibraryFileId, LibraryFileRecord, LibraryFileStatus, MessageId, MessageRecord,
    MessageRole, MessageStatus, PersonaId, PersonaRecord, QuietHoursConfig, RoutineId,
    RoutineRecord, RoutineTargetKind, SalienceScore, SourceRef, TaskId, TaskPriority, TaskRecord,
    TaskStatus, ToolExecutionId, ToolExecutionRecord, ToolExecutionStatus, TurnId,
    TypographyConfig, VerificationDiscrepancy, VerificationQa, VerificationReport, VerifyStage,
    VoiceMetadata,
};
use companion_emotion::EmotionInspectorState;
use companion_heartbeat::HeartbeatDiagnostics;
use companion_progress::ProgressSnapshot;
use companion_ui::beacons::BeaconFilterTab;
use companion_ui::calendar::CalendarTab;
use companion_ui::{ChatWorkspaceView, UiBridge, UiEvent};
use gpui::TestAppContext;
use tokio::sync::{mpsc, watch};

fn make_test_bridge() -> (
    UiBridge,
    mpsc::Receiver<companion_ui::UiCommand>,
    mpsc::Sender<UiEvent>,
    watch::Sender<ProgressSnapshot>,
) {
    let (cmd_tx, cmd_rx) = mpsc::channel(32);
    let (event_tx, event_rx) = mpsc::channel(32);
    let (progress_tx, progress_rx) = watch::channel(ProgressSnapshot::default());
    let (_hb_tx, hb_rx) = watch::channel(HeartbeatDiagnostics::default());
    let typo = TypographyConfig {
        fonts_dir: std::env::temp_dir().join("companion-ui-test-fonts"),
        ..Default::default()
    };
    let bridge = UiBridge {
        cmd_tx,
        event_rx: Some(event_rx),
        progress_rx,
        heartbeat_rx: hb_rx,
        typography: typo,
    };
    (bridge, cmd_rx, event_tx, progress_tx)
}

#[gpui::test]
async fn streaming_deltas_separate_reasoning_and_preserve_cancelled_partial(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx, _event_tx, _progress_tx) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let pid = PersonaId::new();
    let cid = ConversationId::new();
    let msg_id = MessageId::new();
    let turn_id = TurnId::new();

    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Companion".to_owned(),
            conversations: vec![ConversationRecord {
                id: cid,
                persona_id: pid,
                title: "Test Thread".to_owned(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            }],
            active_conversation: cid,
            messages: Vec::new(),
        });
        view.apply_ui_event(UiEvent::MessageAdded(MessageRecord {
            id: msg_id,
            conversation_id: cid,
            persona_id: pid,
            role: MessageRole::Assistant,
            content: String::new(),
            reasoning_content: None,
            status: MessageStatus::Streaming,
            token_count: None,
            created_at: Utc::now(),
        }));
        view.apply_ui_event(UiEvent::TurnStarted {
            conversation_id: cid,
            message_id: msg_id,
            turn_id,
        });
        view.apply_ui_event(UiEvent::StreamReasoningDelta {
            conversation_id: cid,
            message_id: msg_id,
            turn_id,
            delta: "hidden thought".to_owned(),
        });
        view.apply_ui_event(UiEvent::StreamContentDelta {
            conversation_id: cid,
            message_id: msg_id,
            turn_id,
            delta: "visible partial".to_owned(),
        });
        view.apply_ui_event(UiEvent::StreamCancelled {
            conversation_id: cid,
            message_id: msg_id,
            turn_id,
            final_content: "visible partial".to_owned(),
            final_reasoning: Some("hidden thought".to_owned()),
        });
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        let msgs = view.messages();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].content, "visible partial");
        assert_eq!(msgs[0].reasoning_content.as_deref(), Some("hidden thought"));
        assert_eq!(msgs[0].status, MessageStatus::Cancelled);
        assert!(!view.is_reasoning_expanded(msg_id));
    });

    view.update(vcx, |view, cx| {
        view.toggle_reasoning(msg_id);
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert!(view.is_reasoning_expanded(msg_id));
    });
    let _ = EventBus::default();
}

#[gpui::test]
async fn persona_switch_and_emotion_events_update_workspace_state(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx, _event_tx, _progress_tx) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let pid_a = PersonaId::new();
    let pid_b = PersonaId::new();
    let now = Utc::now();
    let persona_a = PersonaRecord {
        id: pid_a,
        schema_version: 1,
        name: "Aegis".to_owned(),
        system_prompt: "You are Aegis.".to_owned(),
        portrait_path: None,
        voice_config: VoiceMetadata::default(),
        baseline_pad: [0.2, 0.1, 0.3],
        decay_rate: 0.05,
        created_at: now,
        updated_at: now,
    };
    let persona_b = PersonaRecord {
        id: pid_b,
        name: "Sora".to_owned(),
        ..persona_a.clone()
    };

    let emotion_a = EmotionInspectorState {
        persona_id: pid_a,
        pad: [0.4, 0.2, 0.1],
        basic_label: "Joy".to_owned(),
        emoji: "😊".to_owned(),
        compound_label: Some("Serenity".to_owned()),
        is_mixed: false,
        longing_intensity: 0.05,
        prompt_prose: "You feel calm and warm.".to_owned(),
    };

    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::PersonasUpdated {
            personas: vec![persona_a.clone(), persona_b.clone()],
            active_persona: Box::new(persona_a.clone()),
            emotion: emotion_a,
            fact_count: 3,
        });
        // Non-active persona memory update must NOT overwrite active persona's fact count.
        view.apply_ui_event(UiEvent::MemoryFactsUpdated {
            persona_id: pid_b,
            fact_count: 99,
        });
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert_eq!(view.active_persona().map(|p| p.id), Some(pid_a));
        assert_eq!(
            view.emotion_state().map(|e| e.basic_label.as_str()),
            Some("Joy")
        );
        assert_eq!(view.fact_count(), 3);
    });

    let emotion_b = EmotionInspectorState {
        persona_id: pid_b,
        pad: [-0.2, 0.3, -0.1],
        basic_label: "Concern".to_owned(),
        emoji: "😟".to_owned(),
        compound_label: None,
        is_mixed: true,
        longing_intensity: 0.12,
        prompt_prose: "You feel focused concern.".to_owned(),
    };

    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::PersonasUpdated {
            personas: vec![persona_a, persona_b],
            active_persona: Box::new(PersonaRecord {
                id: pid_b,
                name: "Sora".to_owned(),
                schema_version: 1,
                system_prompt: "You are Sora.".to_owned(),
                portrait_path: None,
                voice_config: VoiceMetadata::default(),
                baseline_pad: [0.0, 0.0, 0.0],
                decay_rate: 0.05,
                created_at: now,
                updated_at: now,
            }),
            emotion: emotion_b,
            fact_count: 1,
        });
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert_eq!(view.active_persona().map(|p| p.id), Some(pid_b));
        assert_eq!(
            view.emotion_state().map(|e| e.basic_label.as_str()),
            Some("Concern")
        );
        assert_eq!(view.fact_count(), 1);
    });
}

#[gpui::test]
async fn library_prompt_and_verification_panel_state_update_cleanly(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx, _event_tx, _progress_tx) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let cid = ConversationId::new();
    let turn_id = TurnId::new();
    let msg_id = MessageId::new();
    let file_new = LibraryFileRecord {
        id: LibraryFileId::new(),
        rel_path: "guide.md".to_owned(),
        size_bytes: 512,
        mtime_ns: 1234,
        content_hash: Some("abc".to_owned()),
        extension: "md".to_owned(),
        status: LibraryFileStatus::New,
        deferred_until: None,
        declined_at: None,
        chunk_count: 0,
        last_error: None,
        updated_at: Utc::now(),
    };
    let report = VerificationReport {
        message_id: msg_id,
        qa_items: vec![VerificationQa {
            question: "What port?".to_owned(),
            evidence_snippets: vec!["Port 1337".to_owned()],
            evidence_sources: vec!["library:guide.md#chunk:0".to_owned()],
            independent_answer: "Port 1337".to_owned(),
        }],
        discrepancies: vec![VerificationDiscrepancy {
            claim: "Port 9999".to_owned(),
            expected_from_evidence: "Port 1337".to_owned(),
            severity: DiscrepancySeverity::Contradiction,
            evidence_refs: vec!["library:guide.md#chunk:0".to_owned()],
        }],
        was_revised: true,
        created_at: Utc::now(),
    };

    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::LibraryFilesUpdated(vec![file_new]));
        view.apply_ui_event(UiEvent::VerificationSettingChanged(true));
        view.apply_ui_event(UiEvent::VerificationProgress {
            conversation_id: cid,
            message_id: msg_id,
            turn_id,
            stage: VerifyStage::CrossChecking,
        });
        view.apply_ui_event(UiEvent::VerificationReportReady {
            conversation_id: cid,
            message_id: msg_id,
            turn_id: Some(turn_id),
            report: Box::new(report),
        });
        view.toggle_verification_panel(msg_id);
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert_eq!(view.new_library_files().len(), 1);
        assert!(view.verify_enabled());
        assert!(view.is_verification_expanded(msg_id));
        let rep = view.verification_report(msg_id).expect("report stored");
        assert!(rep.was_revised);
        assert_eq!(rep.discrepancies.len(), 1);
    });
}

#[gpui::test]
async fn calendar_hydration_and_tab_switching_work(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx, _event_tx, _progress_tx) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let now = Utc::now();
    let ev_id = EventId::new();
    let t_id = TaskId::new();
    let r_id = RoutineId::new();

    view.update(vcx, |view, cx| {
        view.set_calendar_tab(CalendarTab::Tasks);
        view.apply_ui_event(UiEvent::CalendarUpdated {
            events: vec![CalendarEvent {
                id: ev_id,
                title: "Design Sync".to_owned(),
                description: String::new(),
                starts_at: now,
                ends_at: now + chrono::Duration::hours(1),
                timezone: "America/New_York".to_owned(),
                rrule: None,
                status: EventStatus::Scheduled,
                linked_task_id: Some(t_id),
                routine_id: Some(r_id),
                created_at: now,
                updated_at: now,
            }],
            tasks: vec![TaskRecord {
                id: t_id,
                title: "Verify Sync".to_owned(),
                description: String::new(),
                priority: TaskPriority::High,
                due_at: Some(now),
                status: TaskStatus::Todo,
                parent_task_id: None,
                dependencies: Vec::new(),
                linked_event_id: Some(ev_id),
                routine_id: Some(r_id),
                completed_at: None,
                created_at: now,
                updated_at: now,
            }],
            routines: vec![RoutineRecord {
                id: r_id,
                title: "Daily Review".to_owned(),
                description: String::new(),
                timezone: "UTC".to_owned(),
                starts_at: now,
                rrule: "FREQ=DAILY".to_owned(),
                target_kind: RoutineTargetKind::Both,
                default_priority: TaskPriority::Medium,
                duration_minutes: 30,
                active: true,
                created_at: now,
                updated_at: now,
            }],
        });
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert_eq!(view.calendar_tab(), CalendarTab::Tasks);
        assert_eq!(view.calendar_events().len(), 1);
        assert_eq!(view.calendar_tasks().len(), 1);
        assert_eq!(view.calendar_routines().len(), 1);
    });
}

#[gpui::test]
async fn tool_execution_cards_track_live_lifecycle(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx, _event_tx, _progress_tx) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let msg_id = MessageId::new();
    let exec_id = ToolExecutionId::new();
    let running = ToolExecutionRecord {
        id: exec_id,
        message_id: msg_id,
        tool_name: "task_create".to_owned(),
        sanitized_args_json: r#"{"title":"Benchmark","api_key":"[REDACTED]"}"#.to_owned(),
        result_summary: None,
        error_text: None,
        duration_ms: None,
        status: ToolExecutionStatus::Running,
        created_at: Utc::now(),
    };
    let completed = ToolExecutionRecord {
        result_summary: Some(r#"{"title":"Benchmark","status":"todo"}"#.to_owned()),
        duration_ms: Some(14),
        status: ToolExecutionStatus::Completed,
        ..running.clone()
    };

    view.update(vcx, |view, cx| {
        let cid = ConversationId::new();
        let pid = PersonaId::new();
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Companion".to_owned(),
            conversations: vec![ConversationRecord {
                id: cid,
                persona_id: pid,
                title: "Test".to_owned(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            }],
            active_conversation: cid,
            messages: vec![MessageRecord {
                id: msg_id,
                conversation_id: cid,
                persona_id: pid,
                role: MessageRole::Assistant,
                content: String::new(),
                reasoning_content: None,
                status: MessageStatus::Streaming,
                token_count: None,
                created_at: Utc::now(),
            }],
        });
        view.apply_ui_event(UiEvent::ToolsSettingChanged(true));
        view.apply_ui_event(UiEvent::ToolExecutionUpdated(running));
        view.apply_ui_event(UiEvent::ToolExecutionUpdated(completed));
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert!(view.tools_enabled());
        let cards = view.tool_executions_for(msg_id);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].status, ToolExecutionStatus::Completed);
        assert_eq!(cards[0].duration_ms, Some(14));
    });
}

#[gpui::test]
async fn attention_beacons_rail_drawer_tabs_toast_and_persona_filter_work(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (bridge, _cmd_rx, _event_tx, _progress_tx) = make_test_bridge();
    let (view, vcx) =
        cx.add_window_view(|_, cx| ChatWorkspaceView::new(bridge, None, "Test".to_owned(), cx));

    let now = Utc::now();
    let b1 = Beacon {
        id: BeaconId::new(),
        scope: BeaconScope::Global,
        kind: BeaconKind::EngineHealth {
            status: "unreachable".to_owned(),
            latency_ms: None,
            error_summary: Some("connection refused".to_owned()),
        },
        severity: BeaconSeverity::Critical,
        state: BeaconState::Active,
        salience: SalienceScore::new(0.96),
        dedup_key: "engine:health".to_owned(),
        title: "Engine Unreachable".to_owned(),
        summary: "Cannot reach Dreadnought".to_owned(),
        source_ref: SourceRef::EngineSettings,
        created_at: now,
        updated_at: now,
        expires_at: None,
        escalation_count: 0,
        inject_into_context: true,
    };

    let b1_id = b1.id;
    view.update(vcx, |view, cx| {
        view.apply_ui_event(UiEvent::BeaconsUpdated {
            beacons: vec![b1.clone()],
            rules: vec![BeaconRule::default_for_kind("engine_health")],
            quiet_config: QuietHoursConfig {
                focus_mode: true,
                ..QuietHoursConfig::default()
            },
            toast_beacon: Some(Box::new(b1)),
        });
        assert_eq!(view.toast_beacon().map(|b| b.id), Some(b1_id));
        view.set_beacon_tab(BeaconFilterTab::ActionablePlus);
        view.toggle_beacon_drawer();
        cx.notify();
    });

    view.read_with(vcx, |view, _| {
        assert_eq!(view.active_beacons().len(), 1);
        assert_eq!(view.beacon_tab(), BeaconFilterTab::ActionablePlus);
        assert!(view.show_beacons());
        assert!(view.quiet_config().focus_mode);
        assert!(view.toast_beacon().is_none());
    });
}
