//! Pre-fix reproduction tests for ISS-004 (emotion saturation, lost snapshot fields, mapper, prose).

use companion_core::PersonaId;
use companion_emotion::PersonaEmotionSession;
use companion_emotion::mapper::map_text_to_affect;
use companion_emotion::prompt::project_to_english_prose;

#[test]
fn repro_iss004_30_ticks_do_not_saturate_pad_from_baseline() {
    let pid = PersonaId::new();
    let mut session = PersonaEmotionSession::new(pid, [0.0, 0.0, 0.0], 0.05);
    for _ in 0..30 {
        session.tick();
    }
    let pad = session.inspector_view().pad;
    assert!(
        pad[0].abs() < 0.25 && pad[1].abs() < 0.25 && pad[2].abs() < 0.25,
        "30 idle ticks saturated/drifted PAD far from baseline [0,0,0]: pad={pad:?}"
    );
}

#[test]
fn repro_iss004_snapshot_roundtrip_preserves_direction_and_memory_cue() {
    let pid = PersonaId::new();
    let mut s1 = PersonaEmotionSession::new(pid, [0.0, 0.0, 0.0], 0.05);
    s1.apply_user_message("Thank you! I am so grateful, happy, and love how you helped me!");
    let before_prose = s1.to_prompt_prose();
    let before_compound = s1.inspector_view().compound_label;
    assert!(
        before_prose.contains("user") || before_compound.is_some(),
        "expected UserDirected affect before snapshot: prose={before_prose}, compound={before_compound:?}"
    );

    let snap_json = s1.snapshot_json().expect("serialize snapshot");
    let mut s2 = PersonaEmotionSession::new(pid, [0.0, 0.0, 0.0], 0.05);
    s2.restore_from_json(&snap_json).expect("restore snapshot");

    assert_eq!(
        s2.inspector_view().compound_label,
        before_compound,
        "compound_label lost across snapshot roundtrip"
    );
    assert_eq!(
        s2.to_prompt_prose(),
        before_prose,
        "last_direction lost across snapshot roundtrip"
    );

    // Also verify memory cue preservation across snapshot roundtrip
    let mut m1 = PersonaEmotionSession::new(pid, [0.0, 0.0, 0.0], 0.05);
    m1.apply_user_message("Remember back then when we solved this together?");
    let m_prose = m1.to_prompt_prose();
    let m_snap = m1.snapshot_json().expect("serialize memory snapshot");
    let mut m2 = PersonaEmotionSession::new(pid, [0.0, 0.0, 0.0], 0.05);
    m2.restore_from_json(&m_snap)
        .expect("restore memory snapshot");
    assert_eq!(
        m2.to_prompt_prose(),
        m_prose,
        "has_memory_cue / MemoryDirected lost across snapshot roundtrip"
    );
}

#[test]
fn repro_iss004_mapper_handles_unhappy_negation() {
    let mapped = map_text_to_affect("I am unhappy");
    assert!(
        mapped.delta.pleasure <= 0.0,
        "\"I am unhappy\" must not yield positive pleasure, got {}",
        mapped.delta.pleasure
    );
}

#[test]
fn repro_iss004_anger_prose_avoids_engaged_alert_energy() {
    let pid = PersonaId::new();
    let angry = PersonaEmotionSession::new(pid, [-0.6, 0.6, 0.4], 0.05);
    let view = angry.inspector_view();
    let prose = project_to_english_prose(
        &atrium_emotion::EmotionEngine::new(
            atrium_emotion::EmotionState::from_pad([-0.6, 0.6, 0.4]),
            0.05,
        ),
        atrium_emotion::EmotionDirection::Neutral,
        false,
    );
    assert_eq!(view.basic_label, "Anger");
    assert!(
        !prose.contains("engaged, alert energy"),
        "Anger prose must not advise 'engaged, alert energy': prose={prose}"
    );
    let _ = angry.to_prompt_prose();
}

#[test]
fn accept_iss004_contraction_negation_memory_cues_nan_and_legacy_snapshot() {
    // Contraction negation: "I don't feel happy" must not yield positive pleasure
    let neg = map_text_to_affect("I don't feel happy");
    assert!(
        neg.delta.pleasure < 0.0,
        "contraction negation 'don't' must flip 'happy' pleasure negative, got {}",
        neg.delta.pleasure
    );

    // Multi-word MEMORY_CUES must all trigger has_memory_cue
    for phrase in [
        "Remember back then?",
        "We used to talk here.",
        "Just like last time.",
    ] {
        let mapped = map_text_to_affect(phrase);
        assert!(
            mapped.has_memory_cue,
            "expected has_memory_cue=true for phrase: {phrase}"
        );
    }

    // NaN/Inf baseline_pad & decay_rate sanitization
    let pid = PersonaId::new();
    let mut nan_sess = PersonaEmotionSession::new(pid, [f32::NAN, f32::INFINITY, -2.5], f32::NAN);
    let view = nan_sess.tick();
    assert!(
        view.pad
            .iter()
            .all(|v| v.is_finite() && (-1.0..=1.0).contains(v))
    );

    // Legacy raw atrium_emotion::EmotionSnapshot JSON backward compatibility
    let engine = atrium_emotion::EmotionEngine::new(
        atrium_emotion::EmotionState::new(0.45, 0.15, 0.1),
        0.05,
    )
    .with_seed(99);
    let legacy_json = serde_json::to_string(&engine.snapshot()).expect("legacy json");
    let mut restored = PersonaEmotionSession::new(pid, [0.0; 3], 0.05);
    restored
        .restore_from_json(&legacy_json)
        .expect("legacy raw EmotionSnapshot JSON must restore cleanly");
    assert!((restored.inspector_view().pad[0] - 0.45).abs() < 1e-5);
}
