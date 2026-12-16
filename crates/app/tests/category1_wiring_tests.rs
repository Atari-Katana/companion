#![forbid(unsafe_code)]
#![deny(missing_docs)]
//! Category 1 integration wiring tests for configuration, model context limits,
//! quiet-hours `app_state` persistence, and persona voice metadata persistence.

use std::sync::atomic::{AtomicUsize, Ordering};

use companion::subscribers::update_max_context_from_models;
use companion_core::{AppConfig, QuietHoursConfig, VoiceMetadata};
use companion_engine::ModelInfo;
use companion_signals::SignalService;
use companion_storage::{ChatRepository, Database, PersonaRepository};

fn make_model(id: &str, max_model_len: Option<u32>) -> ModelInfo {
    ModelInfo {
        id: id.to_owned(),
        max_model_len,
        architecture: None,
    }
}

#[test]
fn engine_config_max_context_and_tts_base_url_toml_roundtrip() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let cfg_path = dir.path().join("config.toml");

    // Missing file writes defaults with both fields as `None`.
    let default_cfg = AppConfig::load_or_default(&cfg_path).expect("load default config");
    assert_eq!(default_cfg.engine.max_context_tokens, None);
    assert_eq!(default_cfg.engine.tts_base_url, None);

    let reloaded_default =
        AppConfig::load_or_default(&cfg_path).expect("reload default config from disk");
    assert_eq!(reloaded_default.engine.max_context_tokens, None);
    assert_eq!(reloaded_default.engine.tts_base_url, None);

    // Explicit `Some(...)` values roundtrip through TOML save/load.
    let mut explicit_cfg = reloaded_default;
    explicit_cfg.engine.max_context_tokens = Some(16_384);
    explicit_cfg.engine.tts_base_url = Some("http://127.0.0.1:8880".to_owned());
    explicit_cfg
        .save_to_path(&cfg_path)
        .expect("save explicit config");

    let reloaded_explicit =
        AppConfig::load_or_default(&cfg_path).expect("reload explicit config from disk");
    assert_eq!(reloaded_explicit.engine.max_context_tokens, Some(16_384));
    assert_eq!(
        reloaded_explicit.engine.tts_base_url.as_deref(),
        Some("http://127.0.0.1:8880")
    );
    assert_eq!(reloaded_explicit, explicit_cfg);

    // Clearing back to `None` persists cleanly.
    let mut cleared_cfg = reloaded_explicit;
    cleared_cfg.engine.max_context_tokens = None;
    cleared_cfg.engine.tts_base_url = None;
    cleared_cfg
        .save_to_path(&cfg_path)
        .expect("save cleared config");

    let reloaded_cleared =
        AppConfig::load_or_default(&cfg_path).expect("reload cleared config from disk");
    assert_eq!(reloaded_cleared.engine.max_context_tokens, None);
    assert_eq!(reloaded_cleared.engine.tts_base_url, None);
}

#[test]
fn update_max_context_from_models_respects_pin_clamping_and_empty_models() {
    let target = AtomicUsize::new(8_192);
    let models = [
        make_model("small-model", Some(4_096)),
        make_model("large-model", Some(65_536)),
    ];

    // `pinned_max: Some(16_384)` overrides `ModelInfo::max_model_len`.
    update_max_context_from_models(&models, Some(16_384), &target);
    assert_eq!(target.load(Ordering::Acquire), 16_384);

    // `pinned_max` also clamps to `512..=131_072`.
    update_max_context_from_models(&models, Some(128), &target);
    assert_eq!(target.load(Ordering::Acquire), 512);
    update_max_context_from_models(&models, Some(500_000), &target);
    assert_eq!(target.load(Ordering::Acquire), 131_072);

    // `pinned_max: None` picks largest `ModelInfo::max_model_len` within `512..=131_072`.
    update_max_context_from_models(&models, None, &target);
    assert_eq!(target.load(Ordering::Acquire), 65_536);

    // Lower and upper clamping from advertised `max_model_len`.
    update_max_context_from_models(&[make_model("tiny", Some(256))], None, &target);
    assert_eq!(target.load(Ordering::Acquire), 512);

    update_max_context_from_models(&[make_model("huge", Some(262_144))], None, &target);
    assert_eq!(target.load(Ordering::Acquire), 131_072);

    // Empty models (or models without `max_model_len`) without pin preserve existing value.
    target.store(24_576, Ordering::Release);
    update_max_context_from_models(&[], None, &target);
    assert_eq!(target.load(Ordering::Acquire), 24_576);

    update_max_context_from_models(&[make_model("unbounded", None)], None, &target);
    assert_eq!(target.load(Ordering::Acquire), 24_576);
}

#[tokio::test]
async fn quiet_hours_toast_timeout_secs_persists_via_app_state() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let db_path = dir.path().join("quiet_state.db");

    let expected = QuietHoursConfig {
        enabled: true,
        start_hour: 23,
        start_minute: 15,
        end_hour: 6,
        end_minute: 45,
        focus_mode: false,
        reduced_motion: true,
        toast_timeout_secs: 25,
        context_top_n: 4,
        context_min_salience: 0.4,
    };

    {
        let db = Database::open(&db_path, 5000).await.expect("open db");
        let chat_repo = ChatRepository::new(db.clone());
        let serialized =
            SignalService::serialize_quiet_config(&expected).expect("serialize quiet config");
        let wrote = chat_repo
            .set_app_state("signals_quiet_config", &serialized)
            .await
            .expect("persist signals_quiet_config");
        assert!(wrote, "first write to app_state should execute");
        db.close().await;
    }

    let reopened = Database::open(&db_path, 5000).await.expect("reopen db");
    let chat_repo = ChatRepository::new(reopened.clone());
    let raw = chat_repo
        .get_app_state("signals_quiet_config")
        .await
        .expect("read signals_quiet_config")
        .expect("signals_quiet_config key should exist");
    let restored = SignalService::deserialize_quiet_config(&raw).expect("deserialize quiet config");

    assert_eq!(restored.toast_timeout_secs, 25);
    assert_eq!(restored, expected);
    reopened.close().await;
}

#[tokio::test]
async fn voice_metadata_persists_through_persona_repository_create_and_update() {
    let db = Database::open_in_memory().await.expect("open in-memory db");
    let repo = PersonaRepository::new(db.clone());

    let initial_voice = VoiceMetadata {
        schema_version: 1,
        provider_label: "kokoro".to_owned(),
        voice_id: "af_bella".to_owned(),
        pitch_offset: 1.5,
        speaking_rate: 1.25,
        style_tags: vec!["warm".to_owned(), "clear".to_owned()],
        notes: "Conversational baseline".to_owned(),
    };

    let created = repo
        .create_persona(
            "Aria".to_owned(),
            "You are Aria.".to_owned(),
            None,
            initial_voice.clone(),
            [0.2, 0.1, 0.3],
            0.05,
        )
        .await
        .expect("create persona");

    let fetched = repo
        .get_persona(created.id)
        .await
        .expect("get created persona")
        .expect("persona should exist after create");
    assert_eq!(fetched.voice_config.provider_label, "kokoro");
    assert_eq!(fetched.voice_config.voice_id, "af_bella");
    assert!((fetched.voice_config.speaking_rate - 1.25).abs() < f32::EPSILON);
    assert_eq!(fetched.voice_config, initial_voice);

    let mut updated = fetched;
    updated.voice_config = VoiceMetadata {
        schema_version: 1,
        provider_label: "piper".to_owned(),
        voice_id: "en_US-lessac-medium".to_owned(),
        pitch_offset: -0.5,
        speaking_rate: 0.85,
        style_tags: vec!["measured".to_owned()],
        notes: "Slower narration".to_owned(),
    };
    repo.update_persona(&updated)
        .await
        .expect("update persona voice metadata");

    let after_update = repo
        .get_persona(created.id)
        .await
        .expect("get updated persona")
        .expect("persona should exist after update");
    assert_eq!(after_update.voice_config.provider_label, "piper");
    assert_eq!(after_update.voice_config.voice_id, "en_US-lessac-medium");
    assert!((after_update.voice_config.speaking_rate - 0.85).abs() < f32::EPSILON);
    assert_eq!(after_update.voice_config, updated.voice_config);

    db.close().await;
}
