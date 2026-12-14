//! Integration tests verifying strict persona isolation, persistence, and consolidation in `EngramMemoryService`.

use dreadnought_core::{EventBus, PersonaId};
use dreadnought_memory::EngramMemoryService;
use dreadnought_storage::Database;
use engram::MemoryTier;

#[tokio::test]
async fn persona_memory_isolation_persistence_and_delete_safety() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("engram.db");
    let p_a = PersonaId::new();
    let p_b = PersonaId::new();

    {
        let db = Database::open(&db_path, 5000).await.expect("open db");
        let svc = EngramMemoryService::open(&db, EventBus::default())
            .await
            .expect("open memory");

        svc.store_fact(
            p_a,
            "User's favorite programming language is Rust and prefers Vulkan.",
            MemoryTier::Knowledge,
            Some("preference"),
            Some("conv:a"),
        )
        .await
        .expect("store A");

        svc.store_fact(
            p_b,
            "User enjoys classical piano and baroque counterpoint.",
            MemoryTier::Knowledge,
            Some("preference"),
            Some("conv:b"),
        )
        .await
        .expect("store B");

        let recall_a = svc
            .recall_for_turn(p_a, "Rust Vulkan programming", 5)
            .await
            .expect("recall A");
        assert_eq!(recall_a.len(), 1);
        assert!(recall_a[0].text.contains("Rust"));

        // Persona B querying Persona A's topic MUST return zero Persona A facts
        let cross = svc
            .recall_for_turn(p_b, "Rust Vulkan programming", 5)
            .await
            .expect("cross recall");
        assert!(cross.iter().all(|f| !f.text.contains("Rust")));

        // Consolidation runs cleanly within Persona A scope
        let cons = svc
            .consolidate_persona(p_a, None)
            .await
            .expect("consolidate");
        assert_eq!(cons.llm_calls_used, 0);

        db.close().await;
    }

    // Reopen SQLite file and verify vectors persisted and delete_persona_memory only touches p_a
    let db2 = Database::open(&db_path, 5000).await.expect("reopen");
    let svc2 = EngramMemoryService::open(&db2, EventBus::default())
        .await
        .expect("reopen mem");

    let persisted_a = svc2
        .recall_for_turn(p_a, "Rust Vulkan", 5)
        .await
        .expect("recall after restart");
    assert_eq!(persisted_a.len(), 1);

    svc2.delete_persona_memory(p_a).await.expect("delete p_a");
    assert!(
        svc2.list_persona_facts(p_a)
            .await
            .expect("list A")
            .is_empty()
    );

    let remaining_b = svc2
        .recall_for_turn(p_b, "piano baroque", 5)
        .await
        .expect("recall B intact");
    assert_eq!(remaining_b.len(), 1);
    assert!(remaining_b[0].text.contains("piano"));
    db2.close().await;
}
