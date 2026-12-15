//! Wave 4 Stage B backend & runtime acceptance tests for `ISS-028` and `ISS-031`.

use std::time::Duration;

use chrono::Utc;
use companion::AppRuntime;
use companion_calendar::{CalendarError, CalendarService, CreateRoutineParams};
use companion_core::{
    AppConfig, EventBus, RoutineId, RoutineTargetKind, TaskPriority, VoiceMetadata,
};
use companion_memory::EngramMemoryService;
use companion_persona::{PersonaCreateParams, PersonaManager};
use companion_storage::{CalendarRepository, ChatRepository, Database, StorageError};
use companion_ui::{UiCommand, UiEvent};
use tokio::time::timeout;

fn test_config(tmp: &tempfile::TempDir) -> AppConfig {
    let mut cfg = AppConfig::default();
    cfg.engine.base_url = "http://127.0.0.1:9".to_owned();
    cfg.storage.database_path = tmp.path().join("wave4.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");
    cfg
}

#[tokio::test]
async fn iss028_chat_repository_and_persona_manager_enforce_conversation_ownership() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("chat.db"), 5000)
        .await
        .unwrap();
    let bus = EventBus::new(32);
    let memory = EngramMemoryService::open(&db, bus.clone()).await.unwrap();
    let pm = PersonaManager::initialize(&db, memory, bus).await.unwrap();
    let repo = ChatRepository::new(db.clone());

    let p_a = pm.active_snapshot().persona.id;
    let p_b = pm
        .create_persona(PersonaCreateParams {
            name: "Beta".to_owned(),
            system_prompt: "You are Beta.".to_owned(),
            portrait_path: None,
            voice_config: VoiceMetadata::default(),
            baseline_pad: [0.0, 0.0, 0.0],
            decay_rate: 0.05,
        })
        .await
        .unwrap()
        .id;
    let beta_conv = repo.list_conversations(p_b).await.unwrap()[0].id;

    // Cross-persona rename and delete must fail closed with InvalidOperation.
    let err_rename = repo
        .rename_conversation_for_persona(p_a, beta_conv, "Hijack")
        .await
        .unwrap_err();
    assert!(matches!(err_rename, StorageError::InvalidOperation(_)));

    let err_del = repo.delete_conversation(p_a, beta_conv).await.unwrap_err();
    assert!(matches!(err_del, StorageError::InvalidOperation(_)));
    assert_eq!(repo.list_conversations(p_b).await.unwrap().len(), 1);

    // Owned rename + non-active delete + active delete + sole-thread fallback.
    let c2 = repo.create_conversation(p_a, "Second").await.unwrap();
    let snap_ren = pm
        .rename_conversation(c2.id, "Renamed Second")
        .await
        .unwrap();
    assert!(
        snap_ren
            .conversations
            .iter()
            .any(|c| c.id == c2.id && c.title == "Renamed Second")
    );

    let (snap_del_non_active, active_changed) = pm.delete_conversation(c2.id).await.unwrap();
    assert!(!active_changed);
    assert_eq!(snap_del_non_active.conversations.len(), 1);

    let sole = snap_del_non_active.active_conversation;
    let (snap_del_sole, active_changed_sole) = pm.delete_conversation(sole).await.unwrap();
    assert!(active_changed_sole);
    assert_eq!(snap_del_sole.conversations.len(), 1);
    assert_eq!(snap_del_sole.conversations[0].title, "General");
    assert_ne!(snap_del_sole.active_conversation, sole);
}

#[tokio::test]
async fn iss028_calendar_delete_routine_unlinks_items_and_set_routine_active_toggles() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("cal.db"), 5000)
        .await
        .unwrap();
    let cal = CalendarService::new(&db, EventBus::new(32));
    let cal_repo = CalendarRepository::new(db.clone());

    let routine = cal
        .create_routine(CreateRoutineParams {
            title: "Morning Sync".to_owned(),
            description: String::new(),
            timezone: "UTC".to_owned(),
            starts_at: Utc::now() - chrono::Duration::minutes(2),
            rrule: "FREQ=DAILY;INTERVAL=1".to_owned(),
            target_kind: RoutineTargetKind::Both,
            default_priority: TaskPriority::Medium,
            duration_minutes: 30,
        })
        .await
        .unwrap();

    let summary = cal.run_catchup_tick(Utc::now()).await.unwrap();
    assert!(summary.materialized_count >= 1);

    cal.set_routine_active(routine.id, false).await.unwrap();
    assert!(!cal.list_routines().await.unwrap()[0].active);

    cal.delete_routine(routine.id).await.unwrap();
    assert!(cal.list_routines().await.unwrap().is_empty());
    let events = cal_repo.list_events().await.unwrap();
    assert!(!events.is_empty());
    assert!(events.iter().all(|e| e.routine_id.is_none()));
    let tasks = cal_repo.list_tasks().await.unwrap();
    assert!(!tasks.is_empty());
    assert!(tasks.iter().all(|t| t.routine_id.is_none()));

    let missing = RoutineId::new();
    assert!(matches!(
        cal.delete_routine(missing).await.unwrap_err(),
        CalendarError::NotFound(_)
    ));
    assert!(matches!(
        cal.set_routine_active(missing, true).await.unwrap_err(),
        CalendarError::NotFound(_)
    ));
}

#[test]
fn iss028_and_iss031_runtime_thread_routine_and_async_typography_reload() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg_path = tmp.path().join("config.toml");
    let mut cfg = test_config(&tmp);
    cfg.typography.chat_body.size_px = 15.0;
    cfg.save_to_path(&cfg_path).unwrap();

    let (runtime, mut bridge) =
        AppRuntime::start_with_config_path(cfg.clone(), Some(cfg_path.clone())).unwrap();
    let mut event_rx = bridge.event_rx.take().unwrap();
    let cmd_tx = bridge.cmd_tx.clone();

    runtime.block_on(async move {
        // Wait for initial Hydrated.
        let mut active_cid = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(UiEvent::Hydrated {
                active_conversation,
                ..
            })) = timeout(Duration::from_millis(200), event_rx.recv()).await
            {
                active_cid = Some(active_conversation);
                break;
            }
        }
        let cid1 = active_cid.expect("initial Hydrated");

        // Rename active conversation -> must emit ConversationsUpdated.
        cmd_tx
            .send(UiCommand::RenameConversation {
                conversation_id: cid1,
                title: "Renamed Thread".to_owned(),
            })
            .await
            .unwrap();

        let mut saw_renamed = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(UiEvent::ConversationsUpdated { conversations, .. })) =
                timeout(Duration::from_millis(200), event_rx.recv()).await
                && conversations
                    .iter()
                    .any(|c| c.id == cid1 && c.title == "Renamed Thread")
            {
                saw_renamed = true;
                break;
            }
        }
        assert!(
            saw_renamed,
            "RenameConversation must emit UiEvent::ConversationsUpdated"
        );

        // Update config.toml on disk and trigger async ReloadTypography.
        cfg.typography.chat_body.size_px = 18.5;
        cfg.save_to_path(&cfg_path).unwrap();
        cmd_tx.send(UiCommand::ReloadTypography).await.unwrap();

        let mut saw_typo = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(UiEvent::TypographyUpdated { config, .. })) =
                timeout(Duration::from_millis(200), event_rx.recv()).await
                && (config.chat_body.size_px - 18.5).abs() < 0.01
            {
                saw_typo = true;
                break;
            }
        }
        assert!(
            saw_typo,
            "ReloadTypography must reload config.toml off-thread and emit TypographyUpdated"
        );
    });

    runtime.shutdown();
}
