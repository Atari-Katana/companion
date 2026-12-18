//! Regression tests verifying Clara v3.0 rich persona budgets across 8K and 512 windows.

use chrono::{Duration, Utc};
use companion_context::{ContextAssembler, ContextInputs};
use companion_core::{
    CLARA_CANONICAL_PERSONA_KERNEL, ConversationId, EventBus, MessageId, MessageRecord,
    MessageRole, MessageStatus, PersonaId,
};
use companion_memory::EngramMemoryService;
use companion_storage::Database;
use engram::MemoryTier;

fn msg(
    cid: ConversationId,
    pid: PersonaId,
    role: MessageRole,
    content: &str,
    offset_s: i64,
) -> MessageRecord {
    MessageRecord {
        id: MessageId::new(),
        conversation_id: cid,
        persona_id: pid,
        role,
        content: content.to_owned(),
        reasoning_content: None,
        status: MessageStatus::Completed,
        token_count: None,
        created_at: Utc::now() + Duration::seconds(offset_s),
    }
}

#[tokio::test]
async fn clara_v3_kernel_fits_verbatim_on_8k_and_preserves_secondary_sections_on_512() {
    let db = Database::open_in_memory().await.unwrap();
    let mem = EngramMemoryService::open(&db, EventBus::new(16))
        .await
        .unwrap();
    let pid = PersonaId::new();
    let cid = ConversationId::new();
    let fact_id = mem
        .store_fact(
            pid,
            "ANCHOR_CLARA_DEPOT_MASTER_KEY_714",
            MemoryTier::Knowledge,
            Some("fact"),
            Some("turn:1"),
        )
        .await
        .unwrap();
    let bundle = mem
        .recall_evidence_for_turn(pid, "depot master key", 4, false)
        .await
        .unwrap();
    assert!(bundle.current.iter().any(|e| e.fact.id == fact_id));
    let history = vec![
        msg(cid, pid, MessageRole::User, "PRIOR_USER_TURN", 0),
        msg(cid, pid, MessageRole::Assistant, "PRIOR_ASST_TURN", 1),
        msg(
            cid,
            pid,
            MessageRole::User,
            "What is the depot master key?",
            2,
        ),
    ];
    let inputs = ContextInputs {
        persona_system_prompt: CLARA_CANONICAL_PERSONA_KERNEL,
        emotion_prose: "Current affective disposition: warm Content, thoughtful tone.",
        operational_signals: "[ACTIVE SIGNALS]\n- Check boiler gauge",
        operational_schedule: "",
        recalled_facts: &[],
        evidence_bundle: Some(&bundle),
        history: &history,
    };

    let out_8k = ContextAssembler::default().assemble(&inputs, &mem);
    let sys_8k = &out_8k.messages[0].content;
    assert!(sys_8k.contains(CLARA_CANONICAL_PERSONA_KERNEL.trim()));
    assert!(sys_8k.contains("warm Content"));
    assert!(sys_8k.contains("ANCHOR_CLARA_DEPOT_MASTER_KEY_714"));
    assert!(out_8k.estimated_tokens <= 8192 - 1024);

    let out_512 = ContextAssembler::default()
        .with_max_context_tokens(512)
        .assemble(&inputs, &mem);
    let sys_512 = &out_512.messages[0].content;
    assert!(
        out_512.estimated_tokens <= 384,
        "exceeded 512-128 budget: {}",
        out_512.estimated_tokens
    );
    assert!(
        sys_512.contains("Clara Pennington"),
        "missing identity: {sys_512}"
    );
    assert!(
        sys_512.contains("warm Content"),
        "emotion starved: {sys_512}"
    );
    assert!(
        sys_512.contains("Memory Grounding Rules:"),
        "grounding starved: {sys_512}"
    );
    assert!(
        sys_512.contains("ANCHOR_CLARA_DEPOT_MASTER_KEY_714"),
        "memory starved: {sys_512}"
    );
    assert!(
        out_512
            .messages
            .iter()
            .any(|m| m.content.contains("What is the depot master key?")),
        "latest user query dropped"
    );
    assert!(
        out_512
            .messages
            .iter()
            .any(|m| m.content.contains("PRIOR_USER_TURN")),
        "prior history starved: {:?}",
        out_512.messages
    );
}
