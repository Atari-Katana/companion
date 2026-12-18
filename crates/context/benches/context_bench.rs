//! Criterion benchmarks for deterministic persistence classification and prompt packing.

use chrono::Utc;
use companion_context::{
    ContextAssembler, ContextBudgetConfig, ContextInputs, PersistenceClassifier,
};
use companion_core::{
    ConversationId, EventBus, MessageId, MessageRecord, MessageRole, MessageStatus, PersonaId,
};
use companion_memory::EngramMemoryService;
use companion_storage::Database;
use criterion::{Criterion, black_box, criterion_group, criterion_main};

fn bench_context(c: &mut Criterion) {
    let clf = PersistenceClassifier;
    c.bench_function("context_classify_turn", |b| {
        b.iter(|| {
            black_box(clf.classify(black_box(
                "My name is David and right now we should fix the Vulkan renderer bug.",
            )))
        });
    });

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let mem = rt.block_on(async {
        let db = Database::open_in_memory().await.expect("db");
        EngramMemoryService::open(&db, EventBus::new(16))
            .await
            .expect("mem")
    });

    let cid = ConversationId::new();
    let pid = PersonaId::new();
    let history: Vec<MessageRecord> = (0..40)
        .map(|i| MessageRecord {
            id: MessageId::new(),
            conversation_id: cid,
            persona_id: pid,
            role: if i % 2 == 0 {
                MessageRole::User
            } else {
                MessageRole::Assistant
            },
            content: format!("Turn number {i} discussing Rust architecture and GPUI buffers."),
            reasoning_content: None,
            status: MessageStatus::Completed,
            token_count: None,
            created_at: Utc::now(),
        })
        .collect();
    let asm = ContextAssembler::new(ContextBudgetConfig::default());

    c.bench_function("context_assemble_40_turns", |b| {
        b.iter(|| {
            black_box(asm.assemble(
                &ContextInputs {
                    persona_system_prompt: "You are a precise systems companion.",
                    emotion_prose: "You feel calm and focused.",
                    operational_signals: "[ACTIVE SIGNALS]\n- Engine healthy",
                    operational_schedule: "",
                    recalled_facts: &[],
                    evidence_bundle: None,
                    history: &history,
                },
                &mem,
            ))
        });
    });
}

criterion_group!(benches, bench_context);
criterion_main!(benches);
