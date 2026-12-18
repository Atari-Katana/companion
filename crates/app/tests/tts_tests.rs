//! Integration tests for `companion::tts::TtsService`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use companion::tts::TtsService;
use companion_core::VoiceMetadata;
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

fn make_voice(provider_label: &str, voice_id: &str, speaking_rate: f32) -> VoiceMetadata {
    VoiceMetadata {
        provider_label: provider_label.to_owned(),
        voice_id: voice_id.to_owned(),
        speaking_rate,
        ..VoiceMetadata::default()
    }
}

#[test]
fn build_system_command_args_maps_rates_and_providers() {
    let v_default = make_voice("system", "", 1.0);
    assert_eq!(
        TtsService::build_system_command_args(&v_default, "hello"),
        (
            "espeak-ng",
            vec!["-s".into(), "175".into(), "--".into(), "hello".into()]
        )
    );

    let v_half = make_voice("espeak-ng", "", 0.5);
    assert_eq!(
        TtsService::build_system_command_args(&v_half, "slow"),
        (
            "espeak-ng",
            vec!["-s".into(), "88".into(), "--".into(), "slow".into()]
        )
    );

    let v_double = make_voice("espeak", "", 2.0);
    assert_eq!(
        TtsService::build_system_command_args(&v_double, "fast"),
        (
            "espeak-ng",
            vec!["-s".into(), "350".into(), "--".into(), "fast".into()]
        )
    );

    let v_clamp_low = make_voice("system", "   ", 0.1);
    assert_eq!(
        TtsService::build_system_command_args(&v_clamp_low, "min"),
        (
            "espeak-ng",
            vec!["-s".into(), "88".into(), "--".into(), "min".into()]
        )
    );

    let v_clamp_high = make_voice("kokoro", " en-us ", 5.0);
    assert_eq!(
        TtsService::build_system_command_args(&v_clamp_high, "max"),
        (
            "espeak-ng",
            vec![
                "-s".into(),
                "350".into(),
                "-v".into(),
                "en-us".into(),
                "--".into(),
                "max".into(),
            ]
        )
    );

    let v_spd_default = make_voice("spd-say", "", 1.0);
    assert_eq!(
        TtsService::build_system_command_args(&v_spd_default, "hi"),
        (
            "spd-say",
            vec!["-r".into(), "0".into(), "--".into(), "hi".into()]
        )
    );

    let v_spd_clamped = make_voice("SPD-SAY", "male1", 5.0);
    assert_eq!(
        TtsService::build_system_command_args(&v_spd_clamped, "fast"),
        (
            "spd-say",
            vec![
                "-r".into(),
                "100".into(),
                "-y".into(),
                "male1".into(),
                "--".into(),
                "fast".into(),
            ]
        )
    );

    let v_spd_low = make_voice("spd-say", "", 0.1);
    assert_eq!(
        TtsService::build_system_command_args(&v_spd_low, "slow"),
        (
            "spd-say",
            vec!["-r".into(), "-50".into(), "--".into(), "slow".into()]
        )
    );

    let v_flite_plain = make_voice("flite", "  ", 1.0);
    assert_eq!(
        TtsService::build_system_command_args(&v_flite_plain, "plain"),
        ("flite", vec!["-t".into(), "plain".into()])
    );

    let v_flite_voice = make_voice("flite", "slt", 1.2);
    assert_eq!(
        TtsService::build_system_command_args(&v_flite_voice, "voiced"),
        (
            "flite",
            vec!["-voice".into(), "slt".into(), "-t".into(), "voiced".into()]
        )
    );
}

#[test]
fn none_empty_provider_and_blank_text_are_no_ops() {
    let tts = TtsService::new(None);
    tts.speak("Hello world", &make_voice("none", "", 1.0));
    tts.speak("Hello world", &make_voice(" NONE ", "af_sky", 1.0));
    tts.speak("Hello world", &make_voice("", "", 1.0));
    tts.speak("   \n\t ", &make_voice("kokoro", "af_sky", 1.0));
    tts.stop();
}

#[tokio::test]
async fn http_tts_posts_expected_openai_speech_payload() {
    #[derive(Clone)]
    struct MockState {
        tx: Arc<Mutex<Option<oneshot::Sender<Value>>>>,
    }

    async fn handle_speech(
        State(state): State<MockState>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        if let Ok(mut guard) = state.tx.lock()
            && let Some(sender) = guard.take()
        {
            let _ = sender.send(body);
        }
        (
            StatusCode::OK,
            [("content-type", "audio/wav")],
            b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00".to_vec(),
        )
    }

    let (tx, rx) = oneshot::channel::<Value>();
    let state = MockState {
        tx: Arc::new(Mutex::new(Some(tx))),
    };
    let app = Router::new()
        .route("/v1/audio/speech", post(handle_speech))
        .with_state(state);

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mock_url = format!("http://{addr}");
    let tts = TtsService::new(Some(mock_url));
    let voice = make_voice("kokoro", "af_bella", 5.0);
    tts.speak("Hello \"world\"\nLine 2", &voice);

    let payload = tokio::time::timeout(Duration::from_secs(5), rx)
        .await
        .expect("timed out waiting for /v1/audio/speech POST")
        .expect("oneshot sender dropped");

    tts.stop();
    server.abort();

    assert_eq!(payload["model"], "kokoro");
    assert_eq!(payload["input"], "Hello \"world\"\nLine 2");
    assert_eq!(payload["voice"], "af_bella");
    let speed = payload["speed"].as_f64().expect("numeric speed");
    assert!(
        (speed - 2.0).abs() < 1e-6,
        "expected clamped speed 2.0, got {speed}"
    );
}

#[tokio::test]
async fn http_tts_defaults_empty_voice_to_af_sky() {
    let (tx, rx) = oneshot::channel::<Value>();
    let tx_slot = Arc::new(Mutex::new(Some(tx)));

    let app = Router::new().route(
        "/v1/audio/speech",
        post({
            let tx_slot = Arc::clone(&tx_slot);
            move |Json(body): Json<Value>| {
                let tx_slot = Arc::clone(&tx_slot);
                async move {
                    if let Ok(mut guard) = tx_slot.lock()
                        && let Some(sender) = guard.take()
                    {
                        let _ = sender.send(body);
                    }
                    (StatusCode::OK, b"RIFF\x24\x00\x00\x00WAVE".to_vec())
                }
            }
        }),
    );

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let tts = TtsService::new(Some(format!("http://{addr}/")));
    let voice = make_voice("openai", "   ", 0.1);
    tts.speak("Check defaults", &voice);

    let payload = tokio::time::timeout(Duration::from_secs(5), rx)
        .await
        .expect("timed out waiting for speech request")
        .expect("sender dropped");

    tts.stop();
    server.abort();

    assert_eq!(payload["model"], "kokoro");
    assert_eq!(payload["voice"], "af_sky");
    let speed = payload["speed"].as_f64().expect("numeric speed");
    assert!(
        (speed - 0.5).abs() < 1e-6,
        "expected clamped speed 0.5, got {speed}"
    );
}

#[tokio::test]
async fn stop_cancels_cleanly_and_is_idempotent() {
    let tts = TtsService::new(None);
    tts.stop();
    tts.stop();

    let (started_tx, started_rx) = oneshot::channel::<()>();
    let started_slot = Arc::new(Mutex::new(Some(started_tx)));

    let app = Router::new().route(
        "/v1/audio/speech",
        post({
            let started_slot = Arc::clone(&started_slot);
            move || {
                let started_slot = Arc::clone(&started_slot);
                async move {
                    if let Ok(mut guard) = started_slot.lock()
                        && let Some(tx) = guard.take()
                    {
                        let _ = tx.send(());
                    }
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    StatusCode::OK
                }
            }
        }),
    );

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let slow_tts = TtsService::new(Some(format!("http://{addr}")));
    slow_tts.speak("Cancel me", &make_voice("kokoro", "af_sky", 1.0));

    let _ = tokio::time::timeout(Duration::from_secs(3), started_rx)
        .await
        .expect("mock server should receive request promptly");

    slow_tts.stop();
    slow_tts.stop();
    server.abort();
}

#[tokio::test]
async fn unconfigured_or_cli_tts_emits_ui_error_and_normalizes_v1_suffix() {
    use companion_ui::UiEvent;
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);

    // 1. CLI provider without HTTP fails honestly via UiEvent::StreamError.
    let tts_local = TtsService::new(None).with_event_tx(tx.clone());
    tts_local.speak("Hello", &make_voice("espeak-ng", "", 1.0));
    let ev = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("expected UI error event")
        .expect("channel open");
    assert!(matches!(ev, UiEvent::StreamError { error, .. } if error.contains("disabled")));

    // 2. HTTP TTS base URL ending in `/v1` normalizes to `/v1/audio/speech` (never `/v1/v1/...`).
    let (hit_tx, hit_rx) = oneshot::channel::<()>();
    let hit_slot = Arc::new(Mutex::new(Some(hit_tx)));
    let app = Router::new().route(
        "/v1/audio/speech",
        post({
            let hit_slot = Arc::clone(&hit_slot);
            move || {
                let hit_slot = Arc::clone(&hit_slot);
                async move {
                    if let Ok(mut g) = hit_slot.lock()
                        && let Some(s) = g.take()
                    {
                        let _ = s.send(());
                    }
                    StatusCode::BAD_GATEWAY
                }
            }
        }),
    );
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let tts_v1 = TtsService::new(Some(format!("http://{addr}/v1"))).with_event_tx(tx);
    tts_v1.speak("Check normalization", &make_voice("kokoro", "af_sky", 1.0));
    tokio::time::timeout(Duration::from_secs(3), hit_rx)
        .await
        .expect("normalized `/v1/audio/speech` must be hit")
        .expect("oneshot ok");

    // Failed 502 HTTP status also emits honest UiEvent::StreamError.
    let err_ev = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .expect("expected UI error event on HTTP 502")
        .expect("channel open");
    assert!(matches!(err_ev, UiEvent::StreamError { error, .. } if error.contains("502")));
    server.abort();
}
