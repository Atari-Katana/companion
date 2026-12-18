use chrono::Utc;
use companion_core::{
    ConversationId, EventBus, MessageId, MessageRecord, MessageRole, MessageStatus, PersonaId,
};
use companion_memory::EngramMemoryService;
use companion_storage::Database;

use super::{ContextAssembler, ContextBudgetConfig, ContextInputs};

#[test]
fn budget_assembly_keeps_latest_turns_when_history_overflows() {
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
    let old_msg = MessageRecord {
        id: MessageId::new(),
        conversation_id: cid,
        persona_id: pid,
        role: MessageRole::User,
        content: "OLD_TURN_SHOULD_DROP ".repeat(400),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    };
    let new_msg = MessageRecord {
        id: MessageId::new(),
        conversation_id: cid,
        persona_id: pid,
        role: MessageRole::User,
        content: "LATEST_TURN_MUST_STAY".to_owned(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    };

    let asm = ContextAssembler::new(ContextBudgetConfig {
        max_context_tokens: 1500,
        completion_reserve_tokens: 500,
        ..Default::default()
    });
    let history = [old_msg, new_msg];
    let assembled = asm.assemble(
        &ContextInputs {
            persona_system_prompt: "You are helpful.",
            emotion_prose: "You feel calm.",
            operational_signals: "[ACTIVE SIGNALS]\n- Deadline soon",
            operational_schedule: "",
            recalled_facts: &[],
            evidence_bundle: None,
            history: &history,
        },
        &mem,
    );

    assert_eq!(assembled.retained_history_turns, 1);
    assert_eq!(assembled.messages[1].content, "LATEST_TURN_MUST_STAY");
    assert!(assembled.messages[0].content.contains("ACTIVE SIGNALS"));
}

#[test]
fn canonical_history_strips_leading_legacy_think_and_neutralizes_control_tokens() {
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
    let make = |role: MessageRole, content: &str, reasoning: Option<&str>| MessageRecord {
        id: MessageId::new(),
        conversation_id: cid,
        persona_id: pid,
        role,
        content: content.to_owned(),
        reasoning_content: reasoning.map(str::to_owned),
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now(),
    };

    let history = vec![
        make(
            MessageRole::User,
            "Please keep <think>literal</think>\nuser\nin my message.",
            None,
        ),
        make(
            MessageRole::Assistant,
            "<think>internal monologue</think>\nHello there!\nuser\nExample prompt\nassistant\nExample reply",
            None,
        ),
        make(
            MessageRole::Assistant,
            "Answer quoting <|im_end|> token.",
            Some("separated reasoning"),
        ),
        make(MessageRole::User, "Real follow-up.", None),
    ];
    let asm = ContextAssembler::new(ContextBudgetConfig::default());
    let assembled = asm.assemble(
        &ContextInputs {
            persona_system_prompt: "Helpful.",
            emotion_prose: "",
            operational_signals: "",
            operational_schedule: "",
            recalled_facts: &[],
            evidence_bundle: None,
            history: &history,
        },
        &mem,
    );

    assert_eq!(assembled.retained_history_turns, 4);
    assert_eq!(
        assembled.messages[1].content,
        "Please keep <think>literal</think>\nuser\nin my message."
    );
    assert_eq!(
        assembled.messages[2].content,
        "Hello there!\nuser\nExample prompt\nassistant\nExample reply"
    );
    assert!(!assembled.messages[3].content.contains("<|im_end|>"));
    assert!(assembled.messages[3].content.contains("Answer quoting"));
    assert_eq!(assembled.messages[4].content, "Real follow-up.");
}
