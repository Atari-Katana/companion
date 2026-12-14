//! Integration tests verifying zero state bleed during atomic persona switching and restarts.

use dreadnought_core::{EventBus, VoiceMetadata};
use dreadnought_memory::EngramMemoryService;
use dreadnought_persona::{PersonaCreateParams, PersonaManager};
use dreadnought_storage::Database;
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
