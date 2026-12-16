//! GPUI stream ownership, thread switch preservation, and commutative hydration tests (C-05, C-13, C-14).

use chrono::Utc;
use companion_core::TypographyConfig;
use companion_core::{
    ConversationId, ConversationRecord, MessageId, MessageRecord, MessageRole, MessageStatus,
    PersonaId, PersonaRecord, ToolExecutionId, ToolExecutionRecord, ToolExecutionStatus, TurnId,
    VerifyStage, VoiceMetadata,
};
use companion_emotion::EmotionInspectorState;
use companion_heartbeat::HeartbeatDiagnostics;
use companion_progress::ProgressSnapshot;
use companion_ui::{ChatWorkspaceView, UiBridge, UiEvent};
use gpui::TestAppContext;
use tokio::sync::{mpsc, watch};

fn make_test_bridge() -> UiBridge {
    let (cmd_tx, _cmd_rx) = mpsc::channel(32);
    let (_event_tx, event_rx) = mpsc::channel(32);
    let (_progress_tx, progress_rx) = watch::channel(ProgressSnapshot::default());
    let (_hb_tx, hb_rx) = watch::channel(HeartbeatDiagnostics::default());
    let typo = TypographyConfig {
        fonts_dir: std::env::temp_dir().join("companion-ui-stream-tests"),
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

fn conv(cid: ConversationId, pid: PersonaId, title: &str) -> ConversationRecord {
    let now = Utc::now();
    ConversationRecord {
        id: cid,
        persona_id: pid,
        title: title.to_owned(),
        created_at: now,
        updated_at: now,
    }
}

fn msg(
    id: MessageId,
    cid: ConversationId,
    pid: PersonaId,
    role: MessageRole,
    content: &str,
    status: MessageStatus,
) -> MessageRecord {
    MessageRecord {
        id,
        conversation_id: cid,
        persona_id: pid,
        role,
        content: content.to_owned(),
        reasoning_content: None,
        status,
        token_count: None,
        created_at: Utc::now(),
    }
}

fn persona(pid: PersonaId, name: &str) -> PersonaRecord {
    let now = Utc::now();
    PersonaRecord {
        id: pid,
        schema_version: 1,
        name: name.to_owned(),
        system_prompt: "Helpful.".to_owned(),
        portrait_path: None,
        voice_config: VoiceMetadata::default(),
        baseline_pad: [0.0; 3],
        decay_rate: 0.05,
        created_at: now,
        updated_at: now,
    }
}

fn emotion(pid: PersonaId) -> EmotionInspectorState {
    EmotionInspectorState {
        persona_id: pid,
        pad: [0.1, 0.0, 0.1],
        basic_label: "Calm".to_owned(),
        emoji: "😌".to_owned(),
        compound_label: None,
        is_mixed: false,
        longing_intensity: 0.0,
        prompt_prose: "Calm.".to_owned(),
    }
}

#[gpui::test]
async fn c05_switch_threads_mid_stream_preserves_deltas_tools_verify_and_suppresses_bg_error(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let (view, vcx) = cx.add_window_view(|_, cx| {
        ChatWorkspaceView::new(make_test_bridge(), None, "Test".to_owned(), cx)
    });

    let pid = PersonaId::new();
    let cid_a = ConversationId::new();
    let cid_b = ConversationId::new();
    let msg_a = MessageId::new();
    let turn_a = TurnId::new();
    let exec_id = ToolExecutionId::new();

    view.update(vcx, |view, _| {
        view.apply_ui_event(UiEvent::PersonasUpdated {
            personas: vec![persona(pid, "Aegis")],
            active_persona: Box::new(persona(pid, "Aegis")),
            emotion: emotion(pid),
            fact_count: 0,
        });
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Aegis".to_owned(),
            conversations: vec![conv(cid_a, pid, "Thread A"), conv(cid_b, pid, "Thread B")],
            active_conversation: cid_a,
            messages: vec![],
        });
        view.apply_ui_event(UiEvent::MessageAdded(msg(
            msg_a,
            cid_a,
            pid,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
        )));
        view.apply_ui_event(UiEvent::TurnStarted {
            conversation_id: cid_a,
            message_id: msg_a,
            turn_id: turn_a,
        });
        view.apply_ui_event(UiEvent::StreamContentDelta {
            conversation_id: cid_a,
            message_id: msg_a,
            turn_id: turn_a,
            delta: "Hello ".to_owned(),
        });
        // Switch user view to Thread B while Thread A is still streaming!
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Aegis".to_owned(),
            conversations: vec![conv(cid_a, pid, "Thread A"), conv(cid_b, pid, "Thread B")],
            active_conversation: cid_b,
            messages: vec![],
        });
        // Background deltas, reasoning, verify stage, tool card, and error arrive for A while B is active.
        view.apply_ui_event(UiEvent::StreamReasoningDelta {
            conversation_id: cid_a,
            message_id: msg_a,
            turn_id: turn_a,
            delta: "bg thought".to_owned(),
        });
        view.apply_ui_event(UiEvent::StreamContentDelta {
            conversation_id: cid_a,
            message_id: msg_a,
            turn_id: turn_a,
            delta: "World!".to_owned(),
        });
        view.apply_ui_event(UiEvent::VerificationProgress {
            conversation_id: cid_a,
            message_id: msg_a,
            turn_id: turn_a,
            stage: VerifyStage::CrossChecking,
        });
        view.apply_ui_event(UiEvent::ToolExecutionUpdated(ToolExecutionRecord {
            id: exec_id,
            message_id: msg_a,
            tool_name: "task_list".to_owned(),
            sanitized_args_json: "{}".to_owned(),
            result_summary: Some("ok".to_owned()),
            error_text: None,
            duration_ms: Some(4),
            status: ToolExecutionStatus::Completed,
            created_at: Utc::now(),
        }));
        view.apply_ui_event(UiEvent::StreamError {
            conversation_id: Some(cid_a),
            message_id: None,
            turn_id: None,
            final_content: None,
            final_reasoning: None,
            error: "bg warning".to_owned(),
        });
    });

    view.read_with(vcx, |view, _| {
        assert_eq!(view.active_conversation_id(), Some(cid_b));
        assert!(view.messages().is_empty(), "Thread B must stay clean");
        assert!(
            view.action_banner_error().is_none(),
            "background Thread A error must not pollute active Thread B banner"
        );
    });

    // Switch back to Thread A (even if DB returned stale empty Streaming row).
    view.update(vcx, |view, _| {
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Aegis".to_owned(),
            conversations: vec![conv(cid_a, pid, "Thread A"), conv(cid_b, pid, "Thread B")],
            active_conversation: cid_a,
            messages: vec![msg(
                msg_a,
                cid_a,
                pid,
                MessageRole::Assistant,
                "",
                MessageStatus::Streaming,
            )],
        });
    });

    view.read_with(vcx, |view, _| {
        assert_eq!(view.messages().len(), 1);
        assert_eq!(view.messages()[0].content, "Hello World!");
        assert_eq!(
            view.messages()[0].reasoning_content.as_deref(),
            Some("bg thought")
        );
        assert_eq!(
            view.verification_stage(msg_a),
            Some(&VerifyStage::CrossChecking)
        );
        assert_eq!(view.tool_executions_for(msg_a).len(), 1);
    });
}

#[gpui::test]
async fn c05_stale_hydrated_after_finished_duplicate_events_and_conversations_updated_safe(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let (view, vcx) = cx.add_window_view(|_, cx| {
        ChatWorkspaceView::new(make_test_bridge(), None, "Test".to_owned(), cx)
    });

    let pid_a = PersonaId::new();
    let pid_b = PersonaId::new();
    let cid_a = ConversationId::new();
    let cid_b = ConversationId::new();
    let msg1 = MessageId::new();
    let turn1 = TurnId::new();
    let msg2 = MessageId::new();
    let turn2 = TurnId::new();

    view.update(vcx, |view, _| {
        view.apply_ui_event(UiEvent::PersonasUpdated {
            personas: vec![persona(pid_a, "Alpha"), persona(pid_b, "Beta")],
            active_persona: Box::new(persona(pid_a, "Alpha")),
            emotion: emotion(pid_a),
            fact_count: 0,
        });
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Alpha".to_owned(),
            conversations: vec![conv(cid_a, pid_a, "A"), conv(cid_b, pid_a, "B")],
            active_conversation: cid_a,
            messages: vec![],
        });

        let streaming1 = msg(
            msg1,
            cid_a,
            pid_a,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
        );
        // Duplicate MessageAdded must not insert twice.
        view.apply_ui_event(UiEvent::MessageAdded(streaming1.clone()));
        view.apply_ui_event(UiEvent::MessageAdded(streaming1));
        view.apply_ui_event(UiEvent::TurnStarted {
            conversation_id: cid_a,
            message_id: msg1,
            turn_id: turn1,
        });
        view.apply_ui_event(UiEvent::VerificationProgress {
            conversation_id: cid_a,
            message_id: msg1,
            turn_id: turn1,
            stage: VerifyStage::Drafting,
        });
        view.apply_ui_event(UiEvent::StreamFinished {
            conversation_id: cid_a,
            message_id: msg1,
            turn_id: turn1,
            final_content: "Authoritative final".to_owned(),
            final_reasoning: Some("Authoritative thought".to_owned()),
            token_count: Some(7),
        });
        // Duplicate StreamFinished and late delta/verify must be ignored.
        view.apply_ui_event(UiEvent::StreamContentDelta {
            conversation_id: cid_a,
            message_id: msg1,
            turn_id: turn1,
            delta: " STALE_APPEND".to_owned(),
        });
        view.apply_ui_event(UiEvent::StreamFinished {
            conversation_id: cid_a,
            message_id: msg1,
            turn_id: turn1,
            final_content: "CORRUPT_OVERWRITE".to_owned(),
            final_reasoning: None,
            token_count: Some(999),
        });
        // Stale Hydrated from earlier DB snapshot still showing Streaming must upgrade deterministically!
        view.apply_ui_event(UiEvent::Hydrated {
            persona_name: "Alpha".to_owned(),
            conversations: vec![conv(cid_a, pid_a, "A"), conv(cid_b, pid_a, "B")],
            active_conversation: cid_a,
            messages: vec![msg(
                msg1,
                cid_a,
                pid_a,
                MessageRole::Assistant,
                "",
                MessageStatus::Streaming,
            )],
        });

        // ConversationsUpdated for another thread or wrong persona must never hijack active_conversation!
        view.apply_ui_event(UiEvent::ConversationsUpdated {
            persona_id: pid_a,
            conversations: vec![conv(cid_a, pid_a, "Renamed A"), conv(cid_b, pid_a, "B")],
            active_conversation: cid_b,
        });
        view.apply_ui_event(UiEvent::ConversationsUpdated {
            persona_id: pid_b,
            conversations: vec![conv(cid_b, pid_b, "Foreign")],
            active_conversation: cid_b,
        });

        // Start Turn 2, cancel Turn 2 with verify_stage active -> verify_stages must clear!
        view.apply_ui_event(UiEvent::MessageAdded(msg(
            msg2,
            cid_a,
            pid_a,
            MessageRole::Assistant,
            "",
            MessageStatus::Streaming,
        )));
        view.apply_ui_event(UiEvent::TurnStarted {
            conversation_id: cid_a,
            message_id: msg2,
            turn_id: turn2,
        });
        view.apply_ui_event(UiEvent::VerificationProgress {
            conversation_id: cid_a,
            message_id: msg2,
            turn_id: turn2,
            stage: VerifyStage::CrossChecking,
        });
        // Stale delta from turn1 must NOT touch msg2.
        view.apply_ui_event(UiEvent::StreamContentDelta {
            conversation_id: cid_a,
            message_id: msg2,
            turn_id: turn1,
            delta: "WRONG_TURN".to_owned(),
        });
        view.apply_ui_event(UiEvent::StreamCancelled {
            conversation_id: cid_a,
            message_id: msg2,
            turn_id: turn2,
            final_content: "Partial 2".to_owned(),
            final_reasoning: None,
        });
    });

    view.read_with(vcx, |view, _| {
        assert_eq!(view.active_conversation_id(), Some(cid_a));
        assert_eq!(view.conversations().len(), 2);
        assert_eq!(view.conversations()[0].title, "Renamed A");
        assert_eq!(view.messages().len(), 2);
        assert_eq!(view.messages()[0].status, MessageStatus::Completed);
        assert_eq!(view.messages()[0].content, "Authoritative final");
        assert_eq!(view.messages()[0].token_count, Some(7));
        assert_eq!(view.messages()[1].status, MessageStatus::Cancelled);
        assert_eq!(view.messages()[1].content, "Partial 2");
        assert!(view.verification_stage(msg1).is_none());
        assert!(view.verification_stage(msg2).is_none());
    });
}
