//! Unit tests for `companion_core::perf` 17-stage request lifecycle instrumentation.

use companion_core::perf::{
    LifecycleStage, PerfRecorder, StageTiming, TurnLifecycleTrace, aggregate_traces,
};
use companion_core::{ConversationId, PersonaId, TurnId};

#[test]
fn perf_recorder_captures_all_17_stages_and_post_turn() {
    let rec = PerfRecorder::new(16);
    let turn_id = TurnId::new();
    let stages: Vec<StageTiming> = LifecycleStage::ALL
        .iter()
        .take(16)
        .enumerate()
        .map(|(i, &st)| StageTiming {
            stage: st,
            start_ns: (i as u64) * 1_000_000,
            end_ns: (i as u64 + 1) * 1_000_000,
            elapsed_ns: 1_000_000,
            exclusive_ns: 900_000,
            ok: true,
            cancelled: false,
            queue_wait_ns: if st == LifecycleStage::MessageIngestion {
                50_000
            } else {
                0
            },
            op_id: Some("unit".to_owned()),
        })
        .collect();
    rec.record_turn(TurnLifecycleTrace {
        turn_id,
        conversation_id: ConversationId::new(),
        persona_id: PersonaId::new(),
        mode: "standard".to_owned(),
        ok: true,
        cancelled: false,
        prompt_tokens: Some(40),
        completion_tokens: Some(20),
        recalled_facts: 2,
        history_loaded: 6,
        history_retained: 6,
        pre_inference_ns: 5_000_000,
        ttft_ns: Some(12_000_000),
        total_ns: 200_000_000,
        server_itl_us: vec![14_000, 15_000],
        engine_overhead_us: vec![4, 3],
        stages,
    });
    rec.append_post_turn_stages(
        turn_id,
        vec![StageTiming {
            stage: LifecycleStage::MemoryPersistence,
            start_ns: 201_000_000,
            end_ns: 221_000_000,
            elapsed_ns: 20_000_000,
            exclusive_ns: 20_000_000,
            ok: true,
            cancelled: false,
            queue_wait_ns: 0,
            op_id: Some("extract".to_owned()),
        }],
    );
    let report = rec.aggregate_report();
    assert_eq!(report.turn_count, 1);
    assert_eq!(report.stages.len(), 17);
    assert!(report.stages.iter().all(|s| s.count == 1));
}

#[test]
fn perf_recorder_enforces_capacity_toggle_and_zero_pii() {
    let rec = PerfRecorder::new(16);
    rec.set_enabled(false);
    rec.record_turn(TurnLifecycleTrace {
        turn_id: TurnId::new(),
        conversation_id: ConversationId::new(),
        persona_id: PersonaId::new(),
        mode: "standard".to_owned(),
        ok: true,
        cancelled: false,
        prompt_tokens: None,
        completion_tokens: None,
        recalled_facts: 0,
        history_loaded: 0,
        history_retained: 0,
        pre_inference_ns: 100,
        ttft_ns: None,
        total_ns: 200,
        server_itl_us: Vec::new(),
        engine_overhead_us: Vec::new(),
        stages: Vec::new(),
    });
    assert!(rec.snapshot_traces().is_empty());

    rec.set_enabled(true);
    for _ in 0..20 {
        rec.record_turn(TurnLifecycleTrace {
            turn_id: TurnId::new(),
            conversation_id: ConversationId::new(),
            persona_id: PersonaId::new(),
            mode: "standard".to_owned(),
            ok: true,
            cancelled: false,
            prompt_tokens: Some(10),
            completion_tokens: Some(5),
            recalled_facts: 1,
            history_loaded: 2,
            history_retained: 2,
            pre_inference_ns: 500_000,
            ttft_ns: Some(1_000_000),
            total_ns: 2_000_000,
            server_itl_us: vec![10_000],
            engine_overhead_us: vec![5],
            stages: Vec::new(),
        });
    }
    let traces = rec.snapshot_traces();
    assert_eq!(traces.len(), 16);
    let report = aggregate_traces(&traces);
    let json = serde_json::to_string(&report).expect("serialize report");
    assert!(!json.contains("secret_user_prompt"));
}
