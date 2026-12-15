//! Integration tests for LLM post-turn emotional appraisal prompt building, parsing, and session application.

use companion_core::PersonaId;
use companion_emotion::{
    EmotionDirection, EmotionState, PersonaEmotionSession, build_appraisal_messages,
    parse_appraisal_json,
};

#[test]
fn build_appraisal_messages_produces_system_and_user_tuples() {
    let msgs = build_appraisal_messages("I passed the exam!", "Congratulations, I knew you could!");
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].0, "system");
    assert!(msgs[0].1.contains("d_pleasure"));
    assert!(msgs[0].1.contains("d_arousal"));
    assert!(msgs[0].1.contains("d_dominance"));
    assert!(msgs[0].1.contains("direction_tag"));
    assert!(msgs[0].1.contains("has_memory_cue"));
    assert_eq!(msgs[1].0, "user");
    assert!(msgs[1].1.contains("I passed the exam!"));
    assert!(msgs[1].1.contains("Congratulations, I knew you could!"));
}

#[test]
fn parse_appraisal_json_handles_raw_fenced_and_prose_wrapped_outputs() {
    let raw = r#"{"d_pleasure": 0.18, "d_arousal": 0.07, "d_dominance": 0.05, "direction_tag": "user_directed", "has_memory_cue": false}"#;
    let r1 = parse_appraisal_json(raw).expect("raw JSON");
    assert!((r1.delta.pleasure - 0.18).abs() < 1e-6);
    assert!((r1.delta.arousal - 0.07).abs() < 1e-6);
    assert!((r1.delta.dominance - 0.05).abs() < 1e-6);
    assert_eq!(r1.direction, EmotionDirection::UserDirected);
    assert!(!r1.has_memory_cue);

    let fenced_json = "```json\n{\"d_pleasure\": -0.12, \"d_arousal\": 0.22, \"d_dominance\": -0.04, \"direction_tag\": \"self_directed\"}\n```";
    let r2 = parse_appraisal_json(fenced_json).expect("fenced ```json");
    assert!((r2.delta.pleasure + 0.12).abs() < 1e-6);
    assert_eq!(r2.direction, EmotionDirection::SelfDirected);
    assert!(!r2.has_memory_cue);

    let fenced_plain = "Here is the output:\n```\n{\"d_pleasure\": 0.1, \"d_arousal\": -0.05, \"d_dominance\": 0.0, \"direction\": \"memory_directed\"}\n```";
    let r3 = parse_appraisal_json(fenced_plain).expect("plain ``` fence");
    assert_eq!(r3.direction, EmotionDirection::MemoryDirected);
    assert!(
        r3.has_memory_cue,
        "memory_directed must imply has_memory_cue=true"
    );

    let prose = "Sure! Based on \"that\" exchange with brace } outside, here is the JSON: {\"d_pleasure\": 0.25, \"d_arousal\": 0.10, \"d_dominance\": 0.02, \"direction_tag\": \"neutral\", \"has_memory_cue\": true} Thanks!";
    let r4 = parse_appraisal_json(prose).expect("prose-wrapped JSON");
    assert!((r4.delta.pleasure - 0.25).abs() < 1e-6);
    assert_eq!(r4.direction, EmotionDirection::Neutral);
    assert!(r4.has_memory_cue);
}

#[test]
fn parse_appraisal_json_rejects_non_json_and_non_finite_values() {
    assert!(parse_appraisal_json("").is_none());
    assert!(parse_appraisal_json("I felt happy about that.").is_none());
    assert!(parse_appraisal_json("{not valid json}").is_none());
    assert!(parse_appraisal_json(r#"{"d_pleasure": 0.1}"#).is_none());
    // 1e40 overflows f32 to infinity during serde_json deserialization and must be rejected.
    let overflow = r#"{"d_pleasure": 1e40, "d_arousal": 0.0, "d_dominance": 0.0}"#;
    assert!(parse_appraisal_json(overflow).is_none());
}

#[test]
fn parse_appraisal_json_clamps_axes_and_maps_all_direction_tags() {
    let oversized = r#"{"d_pleasure": 0.95, "d_arousal": -1.4, "d_dominance": 0.42, "direction_tag": "USER", "has_memory_cue": false}"#;
    let clamped = parse_appraisal_json(oversized).expect("clamped JSON");
    assert!((clamped.delta.pleasure - 0.35).abs() < 1e-6);
    assert!((clamped.delta.arousal + 0.35).abs() < 1e-6);
    assert!((clamped.delta.dominance - 0.35).abs() < 1e-6);
    assert_eq!(clamped.direction, EmotionDirection::UserDirected);

    let cases = [
        ("user_directed", EmotionDirection::UserDirected, false),
        ("user", EmotionDirection::UserDirected, false),
        ("self_directed", EmotionDirection::SelfDirected, false),
        ("self", EmotionDirection::SelfDirected, false),
        ("memory_directed", EmotionDirection::MemoryDirected, true),
        ("memory", EmotionDirection::MemoryDirected, true),
        ("neutral", EmotionDirection::Neutral, false),
        ("something_else", EmotionDirection::Neutral, false),
    ];

    for (tag, expected_dir, expected_mem) in cases {
        let json = format!(
            r#"{{"d_pleasure": 0.05, "d_arousal": 0.0, "d_dominance": 0.0, "direction_tag": "{tag}"}}"#
        );
        let res = parse_appraisal_json(&json).expect("valid tag");
        assert_eq!(res.direction, expected_dir, "tag={tag}");
        assert_eq!(res.has_memory_cue, expected_mem, "tag={tag}");
    }
}

#[test]
fn session_apply_external_appraisal_marks_dirty_clamps_and_shifts_pad() {
    let pid = PersonaId::new();
    let mut session = PersonaEmotionSession::new(pid, [0.0, 0.0, 0.0], 0.05);
    assert!(!session.is_dirty());
    assert_eq!(session.dirty_seq(), 0);

    // Apply oversized + non-finite values to verify sanitization and clamping.
    let report = session.apply_external_appraisal(
        EmotionState::new(0.95, 0.80, f32::NAN),
        EmotionDirection::UserDirected,
        false,
    );

    assert!(session.is_dirty());
    assert_eq!(session.dirty_seq(), 1);
    assert!(report.delta_magnitude > 0.0);
    assert!(!report.dominant_emotion.is_empty());

    let view = session.inspector_view();
    assert!(view.pad.iter().all(|v| v.is_finite()));
    assert!(view.pad[0] > 0.0 && view.pad[0] <= 0.35 + 1e-5);
    assert!(view.pad[1] > 0.0 && view.pad[1] <= 0.35 + 1e-5);
    assert_eq!(view.pad[2], 0.0);
    assert!(
        view.prompt_prose
            .contains("warmly/attentively toward the user")
    );

    // Apply a second shift toward memory-directed and verify snapshot preserves it.
    let _ = session.apply_external_appraisal(
        EmotionState::new(0.20, -0.10, 0.05),
        EmotionDirection::MemoryDirected,
        true,
    );
    assert_eq!(session.dirty_seq(), 2);
    let prose = session.to_prompt_prose();
    assert!(prose.contains("shared past context"));

    let snap = session.snapshot_json().expect("serialize");
    let mut restored = PersonaEmotionSession::new(pid, [0.0, 0.0, 0.0], 0.05);
    restored.restore_from_json(&snap).expect("restore");
    assert_eq!(restored.to_prompt_prose(), prose);
}
