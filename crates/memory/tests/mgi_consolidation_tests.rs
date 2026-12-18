//! Wave 2 MGI consolidation safety tests: non-compounding decay, lineage links, gating, conflicts.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Duration, Utc};
use companion_core::{
    AuthorityTier, ConfidenceSource, EpistemicStatus, EventBus, ExtractionMethod,
    MemoryEvidenceRelation, MemoryProvenanceRecord, PersonaId, TemporalValidityKind,
};
use companion_memory::{EngramMemoryService, persona_scope, scope_key};
use companion_storage::{Database, MemoryIntegrityRepository};
use engram::{Fact, LlmClient, MemoryError, MemoryTier};
use serde_json::Value;
use uuid::Uuid;

struct MockSynthLlm;

#[async_trait]
impl LlmClient for MockSynthLlm {
    async fn complete(&self, _system: &str, _user: &str) -> Result<String, MemoryError> {
        Ok("ok".into())
    }

    async fn structured_output(&self, system: &str, _user: &str) -> Result<Value, MemoryError> {
        if system.contains("Summarize") {
            Ok(serde_json::json!({"summaries": ["Consolidated summary referencing user topics."]}))
        } else {
            Ok(serde_json::json!({"insights": ["Tentative pattern across project facts."]}))
        }
    }
}

fn explicit_prov(pid: PersonaId, created_at: chrono::DateTime<Utc>) -> MemoryProvenanceRecord {
    MemoryProvenanceRecord {
        schema_version: 1,
        fact_id: Uuid::nil(),
        epistemic_status: EpistemicStatus::Explicit,
        authority_tier: AuthorityTier::UserExplicit,
        confidence: Some(0.95),
        base_confidence: 0.95,
        confidence_source: ConfidenceSource::UserExplicit,
        source_conversation_id: None,
        source_message_id: None,
        source_persona_id: Some(pid),
        source_timestamp: Some(created_at),
        source_quote_or_ref: Some("Verified user statement".into()),
        extracted_at: created_at,
        extraction_method: ExtractionMethod::DirectUserStatement,
        supporting_evidence_ids: vec!["msg:1".into()],
        legacy_unverified: false,
        temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
        summarized_at: None,
        last_decayed_at: None,
        invalidation_reason: None,
    }
}

#[tokio::test]
async fn consolidation_preserves_lineage_blocks_inflation_and_is_non_compounding() {
    let db = Database::open_in_memory().await.unwrap();
    let svc = EngramMemoryService::open(&db, EventBus::default())
        .await
        .unwrap();
    let mgi = MemoryIntegrityRepository::new(db.clone());
    let pid = PersonaId::new();
    let sk = scope_key(pid);
    let now = Utc::now();

    // 1. Store 26 distinct Explicit Conversation facts + 1 Inferred high-access Conversation fact
    //    + 1 Ambiguous conflict pair.
    let mut source_ids = Vec::new();
    for i in 0..26 {
        let id = svc
            .store_fact_with_provenance(
                pid,
                &format!("Railway branch module {i} inspected cleanly on route section {i}."),
                MemoryTier::Conversation,
                Some("fact"),
                Some("user:log"),
                explicit_prov(pid, now - Duration::days(3)),
            )
            .await
            .unwrap();
        source_ids.push(id);
    }

    // Inferred fact with access_count >= 3 must NEVER promote to Knowledge.
    let inf_id = svc
        .store_fact(
            pid,
            "Speculative guess about weekend timetable adjustment.",
            MemoryTier::Conversation,
            Some("spec"),
            Some("agent_tool:memory_store"),
        )
        .await
        .unwrap();
    sqlx::query("UPDATE facts SET access_count = 10 WHERE id = ?1")
        .bind(inf_id.to_string())
        .execute(db.pool())
        .await
        .unwrap();

    // Ambiguous conflict pair must stay Open across consolidation.
    let _c1 = svc
        .store_fact(
            pid,
            "Atelier workbench uses walnut oak top.",
            MemoryTier::Knowledge,
            Some("fact"),
            Some("user:c1"),
        )
        .await
        .unwrap();
    let _c2 = svc
        .store_fact(
            pid,
            "Atelier workbench uses maple pine top.",
            MemoryTier::Knowledge,
            Some("fact"),
            Some("user:c2"),
        )
        .await
        .unwrap();
    // Force an ambiguous numeric conflict row for scale test:
    let _n1 = svc
        .store_fact(
            pid,
            "Yard siding holds four cars.",
            MemoryTier::Knowledge,
            None,
            Some("user:y1"),
        )
        .await
        .unwrap();
    let _n2 = svc
        .store_fact(
            pid,
            "Yard siding holds six cars.",
            MemoryTier::Knowledge,
            None,
            Some("user:y2"),
        )
        .await
        .unwrap();
    assert!(!svc.list_open_conflicts(pid).await.unwrap().is_empty());

    let llm = Arc::new(MockSynthLlm);
    let r1 = svc
        .consolidate_persona(pid, Some(llm.as_ref()))
        .await
        .unwrap();
    assert!(r1.facts_summarized >= 25);

    // Run 4 more times: decay must NOT compound and no duplicate summaries created.
    for _ in 0..4 {
        let rn = svc
            .consolidate_persona(pid, Some(llm.as_ref()))
            .await
            .unwrap();
        assert_eq!(rn.facts_summarized, 0);
        assert_eq!(rn.facts_decayed, 0);
    }

    // Explicit facts retain confidence >= 0.75 (never collapsed in 3 days / 5 runs).
    let p_first = mgi
        .get_provenance(&sk, source_ids[0])
        .await
        .unwrap()
        .unwrap();
    assert!(p_first.confidence.unwrap_or(0.0) >= 0.75);

    // Inferred fact remained in Conversation (never promoted).
    let all = svc.list_persona_facts(pid).await.unwrap();
    let inf_fact = all.iter().find(|f| f.id == inf_id).unwrap();
    assert_eq!(inf_fact.tier, MemoryTier::Conversation);

    // Derived summary stayed Inferred/ModelInferred with <= 0.70 confidence and N:1 lineage links!
    let summary_fact = all
        .iter()
        .find(|f| f.source.as_deref() == Some("consolidation:summarize"))
        .expect("summary fact created");
    assert_eq!(summary_fact.tier, MemoryTier::Conversation);
    let sum_prov = mgi
        .get_provenance(&sk, summary_fact.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(sum_prov.epistemic_status, EpistemicStatus::Inferred);
    assert_eq!(sum_prov.authority_tier, AuthorityTier::ModelInferred);
    assert!(sum_prov.confidence.unwrap_or(1.0) <= 0.70);

    let links = mgi
        .list_evidence_links_for_derived(&sk, summary_fact.id)
        .await
        .unwrap();
    assert!(links.len() >= 25);
    assert!(
        links
            .iter()
            .all(|l| l.relation == MemoryEvidenceRelation::Summarizes)
    );

    // Open conflict remained discoverable.
    assert!(!svc.list_open_conflicts(pid).await.unwrap().is_empty());
    let _ = persona_scope(pid);
}

#[tokio::test]
async fn explicit_conversation_fact_with_high_access_promotes_without_check_crash() {
    let db = Database::open_in_memory().await.unwrap();
    let svc = EngramMemoryService::open(&db, EventBus::default())
        .await
        .unwrap();
    let pid = PersonaId::new();
    let conv_id = svc
        .store_fact(
            pid,
            "My workshop lathe is a 1947 South Bend.",
            MemoryTier::Conversation,
            Some("fact"),
            Some("turn:c1:msg:m1"),
        )
        .await
        .unwrap();
    sqlx::query("UPDATE facts SET access_count = 5 WHERE id = ?1")
        .bind(conv_id.to_string())
        .execute(db.pool())
        .await
        .unwrap();

    let res = svc.consolidate_persona(pid, None).await.unwrap();
    assert_eq!(res.facts_promoted, 1);

    let facts = svc.list_persona_facts(pid).await.unwrap();
    let promoted = facts.iter().find(|f| f.id == conv_id).unwrap();
    assert_eq!(promoted.tier, MemoryTier::Knowledge);
}

#[tokio::test]
async fn summarization_enforces_formal_degradation_across_decay_hypothetical_and_unknown_authority()
{
    let db = Database::open_in_memory().await.unwrap();
    let svc = EngramMemoryService::open(&db, EventBus::default())
        .await
        .unwrap();
    let mgi = MemoryIntegrityRepository::new(db.clone());
    let old_ts = Utc::now() - Duration::days(365);

    // Part A: 1 old decayed Hypothetical fact + 24 Explicit facts -> summary must stay Hypothetical
    // and confidence <= post-decay confidence (< 0.15).
    let pid_hyp = PersonaId::new();
    let sk_hyp = scope_key(pid_hyp);
    let mut hyp_ids = Vec::with_capacity(25);
    let mut hyp_prov = explicit_prov(pid_hyp, old_ts);
    hyp_prov.epistemic_status = EpistemicStatus::Hypothetical;
    hyp_prov.authority_tier = AuthorityTier::HypotheticalSpeculative;
    hyp_prov.confidence = Some(0.40);
    hyp_prov.base_confidence = 0.40;
    hyp_prov.confidence_source = ConfidenceSource::DeterministicRule;
    hyp_prov.extraction_method = ExtractionMethod::LlmTurnExtraction;
    hyp_prov.source_quote_or_ref = Some("Maybe cedar bridge repainting.".into());
    hyp_prov.supporting_evidence_ids = Vec::new();
    hyp_ids.push(
        svc.store_fact_with_provenance(
            pid_hyp,
            "Maybe the cedar bridge needs repainting next spring.",
            MemoryTier::Conversation,
            Some("fact"),
            Some("user:hyp"),
            hyp_prov,
        )
        .await
        .unwrap(),
    );
    for i in 1..25 {
        hyp_ids.push(
            svc.store_fact_with_provenance(
                pid_hyp,
                &format!("Confirmed logbook entry number {i} on timber grade."),
                MemoryTier::Conversation,
                Some("fact"),
                Some(&format!("turn:t{i}")),
                explicit_prov(pid_hyp, Utc::now()),
            )
            .await
            .unwrap(),
        );
    }
    sqlx::query("UPDATE facts SET created_at = ?1 WHERE id = ?2")
        .bind(old_ts.to_rfc3339())
        .bind(hyp_ids[0].to_string())
        .execute(db.pool())
        .await
        .unwrap();

    let mock_llm = MockSynthLlm;
    let res_hyp = svc
        .consolidate_persona(pid_hyp, Some(&mock_llm))
        .await
        .unwrap();
    assert!(res_hyp.facts_summarized >= 1);

    let decayed_hyp = mgi
        .get_provenance(&sk_hyp, hyp_ids[0])
        .await
        .unwrap()
        .unwrap();
    let decayed_conf = decayed_hyp.confidence.unwrap_or(0.40);
    assert!(
        decayed_conf < 0.15,
        "expected age decay on hyp fact: {decayed_conf}"
    );

    let hyp_facts = svc.list_persona_facts(pid_hyp).await.unwrap();
    let hyp_summaries: Vec<&Fact> = hyp_facts
        .iter()
        .filter(|f| f.source.as_deref() == Some("consolidation:summarize"))
        .collect();
    assert!(!hyp_summaries.is_empty());
    for sf in hyp_summaries {
        let p = mgi.get_provenance(&sk_hyp, sf.id).await.unwrap().unwrap();
        assert_eq!(p.epistemic_status, EpistemicStatus::Hypothetical);
        assert!(
            p.confidence.unwrap_or(1.0) <= decayed_conf,
            "derived summary confidence {:?} exceeded post-decay source {}",
            p.confidence,
            decayed_conf
        );
    }

    // Part B: 1 legacy Unknown(0) authority fact + 24 Explicit facts -> summary must stay Unknown
    // with AuthorityTier::Unknown (0), never LegacyUnverified (5) or Inferred.
    let pid_unk = PersonaId::new();
    let sk_unk = scope_key(pid_unk);
    let mut unk_prov = explicit_prov(pid_unk, Utc::now());
    unk_prov.epistemic_status = EpistemicStatus::Unknown;
    unk_prov.authority_tier = AuthorityTier::Unknown;
    unk_prov.confidence = Some(0.45);
    unk_prov.base_confidence = 0.45;
    unk_prov.confidence_source = ConfidenceSource::LegacyUnrated;
    unk_prov.source_timestamp = None;
    unk_prov.source_quote_or_ref = None;
    unk_prov.extraction_method = ExtractionMethod::LegacyBackfill;
    unk_prov.supporting_evidence_ids = Vec::new();
    unk_prov.legacy_unverified = true;
    svc.store_fact_with_provenance(
        pid_unk,
        "Unattributed unknown-authority workshop note.",
        MemoryTier::Conversation,
        Some("fact"),
        None,
        unk_prov,
    )
    .await
    .unwrap();
    for i in 1..25 {
        svc.store_fact_with_provenance(
            pid_unk,
            &format!("Confirmed ballast inspection entry {i}."),
            MemoryTier::Conversation,
            Some("fact"),
            Some(&format!("turn:u{i}")),
            explicit_prov(pid_unk, Utc::now()),
        )
        .await
        .unwrap();
    }
    let res_unk = svc
        .consolidate_persona(pid_unk, Some(&mock_llm))
        .await
        .unwrap();
    assert!(res_unk.facts_summarized >= 1);

    let unk_facts = svc.list_persona_facts(pid_unk).await.unwrap();
    let unk_summaries: Vec<&Fact> = unk_facts
        .iter()
        .filter(|f| f.source.as_deref() == Some("consolidation:summarize"))
        .collect();
    assert!(!unk_summaries.is_empty());
    for sf in unk_summaries {
        let p = mgi.get_provenance(&sk_unk, sf.id).await.unwrap().unwrap();
        assert_eq!(p.epistemic_status, EpistemicStatus::Unknown);
        assert_eq!(
            p.authority_tier,
            AuthorityTier::Unknown,
            "mixed Unknown(0)+legacy must not promote to LegacyUnverified(5)"
        );
    }
}
