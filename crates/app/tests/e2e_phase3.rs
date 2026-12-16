//! Phase 3 E2E test verifying ~/library prompting + permanent decline + CoV draft isolation + restart recovery.

use std::fs;
use std::net::SocketAddr;
use std::time::Duration;

use axum::routing::{get, post};
use axum::{Json, Router};
use companion::AppRuntime;
use companion_core::{AppConfig, EngineHealthState, LibraryFileStatus};
use companion_ui::{UiCommand, UiEvent};
use serde_json::{Value, json};
use tokio::net::TcpListener;

async fn spawn_phase3_server() -> SocketAddr {
    let app = Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route(
            "/v1/models",
            get(|| async { Json(json!({"object":"list","data":[{"id":"Qwen3.5-9B-nvfp4"}]})) }),
        )
        .route(
            "/v1/chat/completions",
            post(|Json(body): Json<Value>| async move {
                let sys = body["messages"][0]["content"].as_str().unwrap_or("");
                let usr = body["messages"]
                    .as_array()
                    .and_then(|a| a.last())
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or("");

                let reply = if sys.contains("Extract up to") {
                    json!({"questions": ["What wavelength is recorded in the library brief?"]})
                        .to_string()
                } else if sys.contains("Answer the verification question using ONLY") {
                    if usr.contains("DRAFT_LEAK_GUARD") {
                        panic!("Step 3 blind verifier leaked Step 1 draft!");
                    }
                    "The library brief states wavelength 632nm.".to_owned()
                } else if sys.contains("Compare the Draft") {
                    json!({
                        "discrepancies": [{
                            "claim": "wavelength is 999nm",
                            "expected_from_evidence": "wavelength is 632nm",
                            "severity": "contradiction",
                            "evidence_refs": ["library:laser.md#chunk:0"]
                        }]
                    })
                    .to_string()
                } else if sys.contains("Revise the draft") {
                    "Verified answer: the recorded wavelength is 632nm.".to_owned()
                } else {
                    "DRAFT_LEAK_GUARD: the wavelength is 999nm.".to_owned()
                };

                Json(json!({
                    "choices": [{"message": {"role": "assistant", "content": reply}}]
                }))
            }),
        );

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

#[test]
fn phase3_library_decline_ingest_and_cov_revision_survive_restart() {
    let helper_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("helper rt");
    let addr = helper_rt.block_on(spawn_phase3_server());

    let tmp = tempfile::tempdir().expect("tmp");
    let lib_dir = tmp.path().join("library");
    fs::create_dir_all(&lib_dir).expect("mkdir library");
    fs::write(
        lib_dir.join("laser.md"),
        "Optical calibration note: laser wavelength is 632nm.",
    )
    .expect("write laser.md");
    fs::write(lib_dir.join("ignore.txt"), "Declined scratch note.").expect("write ignore.txt");

    let mut cfg = AppConfig::default();
    cfg.engine.base_url = format!("http://{addr}");
    cfg.storage.database_path = tmp.path().join("phase3.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = lib_dir.clone();

    let (verified_msg_id, declined_id) = {
        let (runtime, mut bridge) = AppRuntime::start(cfg.clone()).expect("start");
        let mut rx = bridge.event_rx.take().expect("rx");
        let cmd_tx = bridge.cmd_tx.clone();

        let cid = helper_rt.block_on(async {
            let mut cid = None;
            let mut healthy = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline && (cid.is_none() || !healthy) {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(400), rx.recv()).await
                {
                    match ev {
                        UiEvent::Hydrated {
                            active_conversation,
                            ..
                        } => cid = Some(active_conversation),
                        UiEvent::EngineStatus {
                            state: EngineHealthState::Healthy,
                            ..
                        } => healthy = true,
                        _ => {}
                    }
                }
            }
            cid.expect("cid")
        });

        // Trigger 2 scan ticks so stability gate marks both files New
        let files = helper_rt.block_on(async {
            cmd_tx.send(UiCommand::ScanLibraryNow).await.unwrap();
            cmd_tx.send(UiCommand::ScanLibraryNow).await.unwrap();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline {
                if let Ok(Some(UiEvent::LibraryFilesUpdated(list))) =
                    tokio::time::timeout(Duration::from_millis(400), rx.recv()).await
                    && list.len() == 2
                {
                    return list;
                }
            }
            panic!("timed out waiting for 2 stabilized library files");
        });

        let laser = files.iter().find(|f| f.rel_path == "laser.md").unwrap();
        let ignore = files.iter().find(|f| f.rel_path == "ignore.txt").unwrap();

        // Decline ignore.txt and Ingest laser.md
        helper_rt.block_on(async {
            cmd_tx
                .send(UiCommand::DeclineLibraryFile { file_id: ignore.id })
                .await
                .unwrap();
            cmd_tx
                .send(UiCommand::IngestLibraryFile {
                    file_id: laser.id,
                    allow_declined: false,
                })
                .await
                .unwrap();

            let mut dec_ok = false;
            let mut ing_ok = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while tokio::time::Instant::now() < deadline && (!dec_ok || !ing_ok) {
                if let Ok(Some(UiEvent::LibraryFilesUpdated(list))) =
                    tokio::time::timeout(Duration::from_millis(400), rx.recv()).await
                {
                    dec_ok = list
                        .iter()
                        .any(|f| f.id == ignore.id && f.status == LibraryFileStatus::Declined);
                    ing_ok = list
                        .iter()
                        .any(|f| f.id == laser.id && f.status == LibraryFileStatus::Ingested);
                }
            }
            assert!(dec_ok, "expected ignore.txt to reach Declined state");
            assert!(ing_ok, "expected laser.md to reach Ingested state");
        });

        // Turn ON Chain of Verification and send turn
        let verified_id = helper_rt.block_on(async {
            cmd_tx
                .send(UiCommand::SetVerificationEnabled(true))
                .await
                .unwrap();
            cmd_tx
                .send(UiCommand::SendMessage {
                    conversation_id: cid,
                    text: "What is our recorded laser wavelength?".to_owned(),
                })
                .await
                .unwrap();

            let mut streamed = String::new();
            let mut saw_report = false;
            let mut finished_id = None;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
            while tokio::time::Instant::now() < deadline && (!saw_report || finished_id.is_none()) {
                if let Ok(Some(ev)) =
                    tokio::time::timeout(Duration::from_millis(400), rx.recv()).await
                {
                    match ev {
                        UiEvent::StreamContentDelta { delta, .. } => streamed.push_str(&delta),
                        UiEvent::VerificationReportReady {
                            message_id, report, ..
                        } => {
                            assert!(report.was_revised);
                            assert_eq!(report.discrepancies.len(), 1);
                            saw_report = true;
                            let _ = message_id;
                        }
                        UiEvent::StreamFinished { message_id, .. } => {
                            finished_id = Some(message_id)
                        }
                        _ => {}
                    }
                }
            }
            assert!(!streamed.contains("DRAFT_LEAK_GUARD"));
            assert!(streamed.contains("632nm"));
            finished_id.expect("verified stream finished")
        });

        runtime.shutdown();
        (verified_id, ignore.id)
    };

    // Restart and confirm declined lock + VerificationReport both survive cleanly
    let (runtime2, mut bridge2) = AppRuntime::start(cfg).expect("restart");
    let mut rx2 = bridge2.event_rx.take().expect("rx2");
    helper_rt.block_on(async {
        let mut saw_declined = false;
        let mut saw_report = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && (!saw_declined || !saw_report) {
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(400), rx2.recv()).await
            {
                match ev {
                    UiEvent::LibraryFilesUpdated(list) => {
                        if list
                            .iter()
                            .any(|f| f.id == declined_id && f.status == LibraryFileStatus::Declined)
                        {
                            saw_declined = true;
                        }
                    }
                    UiEvent::VerificationReportReady {
                        message_id, report, ..
                    } if message_id == verified_msg_id && report.was_revised =>
                    {
                        saw_report = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(saw_declined);
        assert!(saw_report);
    });
    runtime2.shutdown();
}
