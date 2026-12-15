//! Integration tests verifying zero state bleed during atomic persona switching and restarts.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use companion_core::{
    EventBus, MessageId, MessageRecord, MessageRole, MessageStatus, VoiceMetadata,
};
use companion_memory::EngramMemoryService;
use companion_persona::{PersonaCreateParams, PersonaManager};
use companion_storage::{ChatRepository, Database, PersonaRepository};
use engram::MemoryTier;

#[tokio::test]
async fn atomic_persona_switch_isolates_emotion_memory_and_survives_restart() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("switch.db");

    let (p_a_id, p_b_id, pad_a_after_affect) = {
        let db = Database::open(&db_path, 5000).await.expect("open db");
        let bus = EventBus::new(32);
        let mem = EngramMemoryService::open(&db, bus.clone())
            .await
            .expect("open mem");
        let mgr = PersonaManager::initialize(&db, mem.clone(), bus)
            .await
            .expect("init mgr");

        let p_a = mgr.active_snapshot().persona;
        let p_b = mgr
            .create_persona(PersonaCreateParams {
                name: "Nova".to_owned(),
                system_prompt: "You are Nova, a formal physicist.".to_owned(),
                portrait_path: None,
                voice_config: VoiceMetadata {
                    provider_label: "kokoro".to_owned(),
                    voice_id: "af_nova".to_owned(),
                    ..Default::default()
                },
                baseline_pad: [-0.1, -0.2, 0.2],
                decay_rate: 0.04,
            })
            .await
            .expect("create B");

        // Mutate Persona A emotion and store Persona A memory
        let (_, view_a) = mgr.apply_user_affect("Thank you! That was awesome and super helpful!");
        mem.store_fact(
            p_a.id,
            "Persona A secret project is Codename Orion.",
            MemoryTier::Knowledge,
            Some("project"),
            Some("test"),
        )
        .await
        .expect("store A fact");

        // Switch atomically to Persona B
        let snap_b = mgr.switch_persona(p_b.id).await.expect("switch to B");
        assert_eq!(snap_b.persona.name, "Nova");
        assert_eq!(snap_b.persona.voice_config.voice_id, "af_nova");
        assert!(snap_b.emotion_inspector.pad[0] < 0.0);
        assert!(
            mem.recall_for_turn(snap_b.persona.id, "Codename Orion", 5)
                .await
                .expect("recall B")
                .is_empty()
        );

        // Switch back to Persona A — exact emotion state & memory must be intact
        let snap_a2 = mgr.switch_persona(p_a.id).await.expect("switch back to A");
        assert_eq!(snap_a2.persona.id, p_a.id);
        assert!((snap_a2.emotion_inspector.pad[0] - view_a.pad[0]).abs() < 1e-5);
        let facts_a = mem
            .recall_for_turn(p_a.id, "Codename Orion", 5)
            .await
            .expect("recall A");
        assert_eq!(facts_a.len(), 1);

        mgr.flush_active_emotion_if_dirty()
            .await
            .expect("flush dirty");
        db.close().await;
        (p_a.id, p_b.id, view_a.pad)
    };

    // Restart and confirm active persona (A), emotion snapshot, and both personas' isolation survived
    let db2 = Database::open(&db_path, 5000).await.expect("reopen");
    let bus2 = EventBus::new(32);
    let mem2 = EngramMemoryService::open(&db2, bus2.clone())
        .await
        .expect("reopen mem");
    let mgr2 = PersonaManager::initialize(&db2, mem2.clone(), bus2)
        .await
        .expect("reopen mgr");

    let restored = mgr2.active_snapshot();
    assert_eq!(restored.persona.id, p_a_id);
    assert!((restored.emotion_inspector.pad[0] - pad_a_after_affect[0]).abs() < 1e-5);
    assert_eq!(mgr2.list_personas().await.expect("list").len(), 2);

    // Deleting Persona B leaves Persona A untouched
    mgr2.delete_persona(p_b_id).await.expect("delete B");
    assert_eq!(mgr2.list_personas().await.expect("list").len(), 1);
    db2.close().await;
}

#[tokio::test]
async fn repro_iss002_self_switch_does_not_deadlock_under_tick_contention() {
    let db = Database::open_in_memory().await.expect("db");
    let bus = EventBus::new(16);
    let mem = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("mem");
    let mgr = Arc::new(
        PersonaManager::initialize(&db, mem, bus)
            .await
            .expect("init"),
    );
    let active_id = mgr.active_snapshot().persona.id;
    let stop = Arc::new(AtomicBool::new(false));

    let tick_mgr = Arc::clone(&mgr);
    let tick_stop = Arc::clone(&stop);
    let ticker = std::thread::spawn(move || {
        while !tick_stop.load(Ordering::Acquire) {
            let _ = tick_mgr.tick_active_emotion();
            std::thread::yield_now();
        }
    });

    let sw_mgr = Arc::clone(&mgr);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        rt.block_on(async move {
            for _ in 0..500 {
                let _ = sw_mgr.switch_persona(active_id).await;
            }
        });
        let _ = tx.send(());
    });

    let completed = rx.recv_timeout(Duration::from_secs(2));
    stop.store(true, Ordering::Release);
    if completed.is_ok() {
        let _ = ticker.join();
    }
    assert!(
        completed.is_ok(),
        "switch_persona(active_id) deadlocked due to re-entrant RwLock::read() under writer contention"
    );
}

#[tokio::test]
async fn repro_iss003_select_conversation_rejects_cross_persona_ownership() {
    let db = Database::open_in_memory().await.expect("db");
    let bus = EventBus::new(16);
    let mem = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("mem");
    let mgr = PersonaManager::initialize(&db, mem, bus)
        .await
        .expect("init");

    let conv_a = mgr.active_snapshot().active_conversation;
    let p_b = mgr
        .create_persona(PersonaCreateParams {
            name: "Beta".to_owned(),
            system_prompt: "Beta".to_owned(),
            portrait_path: None,
            voice_config: VoiceMetadata::default(),
            baseline_pad: [0.0; 3],
            decay_rate: 0.05,
        })
        .await
        .expect("create B");

    mgr.switch_persona(p_b.id).await.expect("switch B");
    let res = mgr.select_conversation(conv_a).await;
    assert!(
        res.is_err(),
        "select_conversation allowed Persona B to select Persona A's conversation"
    );
}

#[tokio::test]
async fn repro_iss005_delete_persona_preserves_live_turns() {
    let db = Database::open_in_memory().await.expect("db");
    let bus = EventBus::new(16);
    let mem = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("mem");
    let mgr = PersonaManager::initialize(&db, mem, bus)
        .await
        .expect("init");
    let snap_init = mgr.active_snapshot();
    let p_a = snap_init.persona.id;
    let cid_a = snap_init.active_conversation;
    let ts = snap_init.persona.created_at;

    let p_b = mgr
        .create_persona(PersonaCreateParams {
            name: "Disposable".to_owned(),
            system_prompt: "temp".to_owned(),
            portrait_path: None,
            voice_config: VoiceMetadata::default(),
            baseline_pad: [0.0; 3],
            decay_rate: 0.05,
        })
        .await
        .expect("create B");

    let chat = ChatRepository::new(db.clone());
    chat.insert_message(&MessageRecord {
        id: MessageId::new(),
        conversation_id: cid_a,
        persona_id: p_a,
        role: MessageRole::User,
        content: "Keep this live chat turn!".to_owned(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: ts,
    })
    .await
    .expect("insert turn");

    let snap_after_del = mgr.delete_persona(p_b.id).await.expect("delete B");
    assert_eq!(
        snap_after_del.messages.len(),
        1,
        "delete_persona returned stale snapshot (0 messages) that would wipe live chat UI"
    );
}

#[tokio::test]
async fn repro_iss005_flush_failure_retains_dirty_flag() {
    let db = Database::open_in_memory().await.expect("db");
    let bus = EventBus::new(16);
    let mem = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("mem");
    let mgr = PersonaManager::initialize(&db, mem, bus)
        .await
        .expect("init");

    let _ = mgr.apply_user_affect("Thank you! That was awesome!");
    db.close().await;
    let first_flush = mgr.flush_active_emotion_if_dirty().await;
    assert!(first_flush.is_err(), "flush on closed DB must fail");
    let second_flush = mgr.flush_active_emotion_if_dirty().await;
    assert!(
        second_flush.is_err(),
        "dirty flag was cleared prematurely before DB write succeeded (second flush returned {second_flush:?})"
    );
}

#[tokio::test]
async fn accept_iss005_corrupt_emotion_snapshot_falls_back_to_baseline() {
    let db = Database::open_in_memory().await.expect("db");
    let chat = ChatRepository::new(db.clone());
    let personas = PersonaRepository::new(db.clone());
    let pid = chat.ensure_default_persona().await.expect("default");
    personas
        .save_emotion_snapshot(pid, "{not-valid-emotion-json")
        .await
        .expect("seed corrupt json");

    let bus = EventBus::new(16);
    let mem = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("mem");
    let mgr = PersonaManager::initialize(&db, mem, bus)
        .await
        .expect("corrupt emotion snapshot must fall back cleanly instead of failing init");
    assert_eq!(mgr.active_snapshot().persona.id, pid);
}

#[tokio::test]
async fn accept_iss005_update_persona_updates_active_baseline_without_losing_direction() {
    let db = Database::open_in_memory().await.expect("db");
    let bus = EventBus::new(16);
    let mem = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("mem");
    let mgr = PersonaManager::initialize(&db, mem, bus)
        .await
        .expect("init");

    let _ = mgr.apply_user_affect("Thank you for helping me!");
    let mut updated = mgr.active_snapshot().persona;
    updated.baseline_pad = [0.65, 0.25, 0.30];
    updated.decay_rate = 0.5;
    mgr.update_persona(updated).await.expect("update persona");

    let snap_after_update = mgr.active_snapshot();
    assert_eq!(snap_after_update.persona.baseline_pad, [0.65, 0.25, 0.30]);
    assert!(
        snap_after_update
            .emotion_prose
            .contains("oriented warmly/attentively toward the user"),
        "direction lost after update_persona: {}",
        snap_after_update.emotion_prose
    );

    // Ticking should now pull PAD toward the updated [0.65, 0.25, 0.30] baseline
    let mut view = snap_after_update.emotion_inspector;
    for _ in 0..10 {
        view = mgr.tick_active_emotion();
    }
    assert!(
        view.pad[0] > 0.45,
        "expected PAD pleasure to converge toward new baseline 0.65, got {:?}",
        view.pad
    );
}
