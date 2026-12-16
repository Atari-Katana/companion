//! Tests for C-04 persona/epoch scoping of emotion affect and delayed appraisals.

use companion_core::{EventBus, VoiceMetadata};
use companion_emotion::{EmotionDirection, EmotionState};
use companion_memory::EngramMemoryService;
use companion_persona::{PersonaCreateParams, PersonaManager};
use companion_storage::Database;

#[tokio::test]
async fn c04_epoch_rejects_stale_appraisal_after_switch_or_newer_turn_but_allows_ticks() {
    let db = Database::open_in_memory().await.expect("db");
    let bus = EventBus::new(16);
    let mem = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("mem");
    let mgr = PersonaManager::initialize(&db, mem, bus)
        .await
        .expect("init");

    let p_a = mgr.active_snapshot().persona.id;
    let p_b = mgr
        .create_persona(PersonaCreateParams {
            name: "Beta".to_owned(),
            system_prompt: "Formal".to_owned(),
            portrait_path: None,
            voice_config: VoiceMetadata::default(),
            baseline_pad: [-0.2, 0.0, 0.0],
            decay_rate: 0.05,
        })
        .await
        .expect("create B")
        .id;

    // Turn 1 on Persona A
    let (epoch_a1, _, _) = mgr
        .apply_user_affect_for_persona(p_a, "Hello A!")
        .expect("persona A active");

    // 1Hz heartbeat ticks while Turn 1's LLM appraisal is in flight MUST NOT invalidate epoch_a1!
    for _ in 0..5 {
        let _ = mgr.tick_active_emotion();
    }
    let applied = mgr.apply_external_appraisal_for_persona(
        p_a,
        epoch_a1,
        EmotionState::new(0.4, 0.1, 0.0),
        EmotionDirection::UserDirected,
        false,
    );
    assert!(
        applied.is_some(),
        "1Hz heartbeat ticks must not invalidate pending turn's affect_epoch"
    );

    // Turn 2 on Persona A -> Turn 1 delayed appraisal (still holding epoch_a1) must be rejected.
    let (epoch_a2, _, _) = mgr
        .apply_user_affect_for_persona(p_a, "Another prompt on A")
        .expect("persona A turn 2");
    assert_ne!(epoch_a2, epoch_a1);
    let stale_after_turn = mgr.apply_external_appraisal_for_persona(
        p_a,
        epoch_a1,
        EmotionState::new(-0.8, 0.8, -0.5),
        EmotionDirection::SelfDirected,
        true,
    );
    assert!(
        stale_after_turn.is_none(),
        "stale delayed appraisal from earlier turn must be rejected"
    );

    // Switch to Persona B -> appraisal for Persona A must be rejected & never touch B's PAD!
    let snap_b = mgr.switch_persona(p_b).await.expect("switch B");
    let pad_b_before = snap_b.emotion_inspector.pad;

    let stale_cross_persona = mgr.apply_external_appraisal_for_persona(
        p_a,
        epoch_a2,
        EmotionState::new(0.9, 0.9, 0.9),
        EmotionDirection::UserDirected,
        true,
    );
    assert!(stale_cross_persona.is_none());
    assert_eq!(
        mgr.active_snapshot().emotion_inspector.pad,
        pad_b_before,
        "delayed Persona A appraisal must never overwrite Persona B emotion state"
    );

    // User affect scoped to inactive Persona A must also return None.
    assert!(
        mgr.apply_user_affect_for_persona(p_a, "stale turn for A")
            .is_none()
    );

    // Even after switching back A -> B -> A, stale epoch_a2 from before the switch must be rejected!
    let _ = mgr.switch_persona(p_a).await.expect("switch back A");
    assert!(
        mgr.apply_external_appraisal_for_persona(
            p_a,
            epoch_a2,
            EmotionState::new(0.5, 0.5, 0.5),
            EmotionDirection::UserDirected,
            false,
        )
        .is_none(),
        "monotonic affect_epoch must reject pre-switch appraisals even after switching back to Persona A"
    );
}
