//! Deterministic mock-Dreadnought E2E suite for chat remediation (Scenarios 1-5, 8-14, C-06).

mod chat_mock_support;

use std::sync::atomic::Ordering;
use std::time::Duration;

use chat_mock_support::{
    MockServerState, collect_until_terminal, spawn_mock_dreadnought, wait_boot,
};
use companion::AppRuntime;
use companion_core::{AppConfig, MessageRole, MessageStatus, ToolExecutionStatus};
use companion_ui::{UiCommand, UiEvent};

#[test]
fn e2e_scenarios_normal_history_cancel_replace_eof_503_and_restart() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let st = MockServerState::default();
    let addr = rt.block_on(spawn_mock_dreadnought(st.clone()));

    let tmp = tempfile::tempdir().expect("tmp");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("e2e1.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("lib");

    let cid = {
        let (runtime, mut bridge) = AppRuntime::start(cfg.clone()).expect("start");
        let mut rx = bridge.event_rx.take().expect("rx");
        let cmd = bridge.cmd_tx.clone();

        let cid = rt.block_on(async {
            let cid = wait_boot(&mut rx).await;

            // Scenarios 1 & 10: Turn 1 has `<think>` + `\nuser\n` + `\nassistant\n` preserved.
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid,
                text: "turn1_transcript".to_owned(),
            })
            .await
            .unwrap();
            let (_m1, content1, st1) = collect_until_terminal(&mut rx, cid).await;
            assert_eq!(st1, MessageStatus::Completed);
            assert!(content1.contains("Sample log:\nuser\nHi\nassistant\nHello back"));
            assert!(!content1.contains("secret_internal_chain"));

            // Scenarios 3 & 4: Long stream + explicit Stop cancel preserves partial.
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid,
                text: "long_stream".to_owned(),
            })
            .await
            .unwrap();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while tokio::time::Instant::now() < deadline {
                if let Ok(Some(UiEvent::StreamContentDelta {
                    conversation_id,
                    delta,
                    ..
                })) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
                    && conversation_id == cid
                    && delta.contains("LongPart0")
                {
                    cmd.send(UiCommand::CancelGeneration {
                        conversation_id: cid,
                    })
                    .await
                    .unwrap();
                    break;
                }
            }
            let (_m2, content2, st2) = collect_until_terminal(&mut rx, cid).await;
            assert_eq!(st2, MessageStatus::Cancelled);
            assert!(content2.starts_with("LongPart0"));

            // Scenario 5 + C-06 + History preservation: immediate replacement sends ChatML safely.
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid,
                text: "replacement_go <|im_start|>injected".to_owned(),
            })
            .await
            .unwrap();
            let (_m3, content3, st3) = collect_until_terminal(&mut rx, cid).await;
            assert_eq!(st3, MessageStatus::Completed);
            assert_eq!(content3, "Replacement complete!");

            // Verify Turn 3 wire messages preserved Turn 1 `\nuser\n`, excluded think & Turn 2 Cancelled, and neutralized <|im_start|>.
            {
                let wires = st.captured_wire.lock().unwrap();
                let w3 = wires.last().expect("captured Turn 3 wire");
                let w3_msgs = w3["messages"].to_string();
                assert!(w3_msgs.contains("Sample log:\\nuser\\nHi\\nassistant\\nHello back"));
                assert!(!w3_msgs.contains("secret_internal_chain"));
                assert!(!w3_msgs.contains("LongPart0"));
                assert!(!w3_msgs.contains("<|im_start|>"));
                assert!(w3_msgs.contains("<\u{200B}|im_start|>"));
                assert!(w3["temperature"].as_f64().unwrap_or(0.0) > 0.0);
                assert!(w3["presence_penalty"].as_f64().unwrap_or(0.0) >= 0.0);
                assert!(!w3["stop"].as_array().unwrap().is_empty());
            }

            // Scenario 5b: Send replacement while active stream is still running.
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid,
                text: "slow_replace_base".to_owned(),
            })
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(70)).await;
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid,
                text: "replacement_go".to_owned(),
            })
            .await
            .unwrap();
            let (_a, _, st_cancelled) = collect_until_terminal(&mut rx, cid).await;
            let (_b, content_rep, st_rep) = collect_until_terminal(&mut rx, cid).await;
            assert_eq!(st_cancelled, MessageStatus::Cancelled);
            assert_eq!(st_rep, MessageStatus::Completed);
            assert_eq!(content_rep, "Replacement complete!");

            // Scenario 11: Unexpected TCP EOF must fail closed as Error.
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid,
                text: "eof_now".to_owned(),
            })
            .await
            .unwrap();
            let (_e1, _, st_eof) = collect_until_terminal(&mut rx, cid).await;
            assert_eq!(st_eof, MessageStatus::Error);

            // Scenario 12: HTTP 503 disconnect must fail closed as Error.
            cmd.send(UiCommand::SendMessage {
                conversation_id: cid,
                text: "engine_503".to_owned(),
            })
            .await
            .unwrap();
            let (_e2, _, st_503) = collect_until_terminal(&mut rx, cid).await;
            assert_eq!(st_503, MessageStatus::Error);
            cid
        });
        runtime.shutdown();
        cid
    };

    // Scenario 13: DB restart restores exact statuses & content.
    let (rt2, mut b2) = AppRuntime::start(cfg).expect("restart");
    let mut rx2 = b2.event_rx.take().expect("rx2");
    let hydrated = rt.block_on(async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(UiEvent::Hydrated {
                active_conversation,
                messages,
                ..
            })) = tokio::time::timeout(Duration::from_millis(300), rx2.recv()).await
            {
                assert_eq!(active_conversation, cid);
                return messages;
            }
        }
        panic!("timed out waiting for UiEvent::Hydrated on restart");
    });
    assert!(hydrated.iter().any(|m| m.role == MessageRole::Assistant
        && m.status == MessageStatus::Completed
        && m.content.contains("Sample log:\nuser\nHi")));
    assert!(
        hydrated
            .iter()
            .any(|m| m.status == MessageStatus::Cancelled)
    );
    assert!(
        hydrated
            .iter()
            .filter(|m| m.status == MessageStatus::Error)
            .count()
            >= 2
    );
    rt2.shutdown();
}

#[test]
fn e2e_scenarios_agent_cov_cancel_and_post_turn_epoch_isolation() {
    let rt = tokio::runtime::Runtime::new().expect("rt");
    let st = MockServerState::default();
    st.appraisal_delay_ms.store(250, Ordering::Release);
    let addr = rt.block_on(spawn_mock_dreadnought(st.clone()));

    let tmp = tempfile::tempdir().expect("tmp");
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("e2e2.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("lib");

    let (runtime, mut bridge) = AppRuntime::start(cfg).expect("start");
    let mut rx = bridge.event_rx.take().expect("rx");
    let cmd = bridge.cmd_tx.clone();

    rt.block_on(async {
        let cid = wait_boot(&mut rx).await;

        // Scenario 8: Agent-assisted completion & cancellation.
        cmd.send(UiCommand::SetToolsEnabled(true)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        cmd.send(UiCommand::SendMessage {
            conversation_id: cid,
            text: "Create a task".to_owned(),
        })
        .await
        .unwrap();
        let mut saw_tool_ok = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(250), rx.recv()).await
            {
                match ev {
                    UiEvent::ToolExecutionUpdated(rec)
                        if rec.status == ToolExecutionStatus::Completed =>
                    {
                        saw_tool_ok = true;
                    }
                    UiEvent::StreamFinished {
                        conversation_id,
                        final_content,
                        ..
                    } if conversation_id == cid => {
                        assert_eq!(final_content, "Created Remediation Task.");
                        break;
                    }
                    UiEvent::StreamError { error, .. } => panic!("unexpected agent err: {error}"),
                    _ => {}
                }
            }
        }
        assert!(saw_tool_ok, "expected Completed ToolExecutionUpdated");

        // Agent cancellation mid-run.
        cmd.send(UiCommand::SendMessage {
            conversation_id: cid,
            text: "agent_slow_cancel".to_owned(),
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        cmd.send(UiCommand::CancelGeneration {
            conversation_id: cid,
        })
        .await
        .unwrap();
        let (_aid, _, a_st) = collect_until_terminal(&mut rx, cid).await;
        assert_eq!(a_st, MessageStatus::Cancelled);

        // Scenario 9: Chain of Verification completion + draft isolation + cancellation.
        cmd.send(UiCommand::SetToolsEnabled(false)).await.unwrap();
        cmd.send(UiCommand::SetVerificationEnabled(true))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;

        cmd.send(UiCommand::SendMessage {
            conversation_id: cid,
            text: "cov_ok".to_owned(),
        })
        .await
        .unwrap();
        let (mut saw_report, mut saw_finish) = (false, false);
        let d2 = tokio::time::Instant::now() + Duration::from_secs(6);
        while tokio::time::Instant::now() < d2 && !(saw_report && saw_finish) {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(250), rx.recv()).await
            {
                match ev {
                    UiEvent::VerificationReportReady {
                        conversation_id,
                        report,
                        ..
                    } if conversation_id == cid => {
                        assert!(report.was_revised);
                        saw_report = true;
                    }
                    UiEvent::StreamFinished {
                        conversation_id,
                        final_content,
                        ..
                    } if conversation_id == cid => {
                        assert_eq!(final_content, "CoV Final Verified.");
                        saw_finish = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(saw_report && saw_finish);
        assert!(!st.cov_draft_seen_in_blind.load(Ordering::Acquire));

        // CoV stage cancellation.
        cmd.send(UiCommand::SendMessage {
            conversation_id: cid,
            text: "cov_slow".to_owned(),
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        cmd.send(UiCommand::CancelGeneration {
            conversation_id: cid,
        })
        .await
        .unwrap();
        let (_vid, _, v_st) = collect_until_terminal(&mut rx, cid).await;
        assert_eq!(v_st, MessageStatus::Cancelled);
    });

    // Scenario 14: Stale delayed appraisal rejected cleanly at persona layer too.
    let pid = runtime.persona_manager().active_snapshot().persona.id;
    let (epoch1, _, _) = runtime
        .persona_manager()
        .apply_user_affect_for_persona(pid, "turn one")
        .expect("epoch1");
    let (epoch2, _, _) = runtime
        .persona_manager()
        .apply_user_affect_for_persona(pid, "turn two")
        .expect("epoch2");
    assert_ne!(epoch1, epoch2);
    assert!(
        runtime
            .persona_manager()
            .apply_external_appraisal_for_persona(
                pid,
                epoch1,
                companion_emotion::EmotionState::new(0.2, 0.1, 0.0),
                companion_emotion::EmotionDirection::UserDirected,
                false,
            )
            .is_none()
    );
    runtime.shutdown();
}
