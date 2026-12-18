use chrono::{Duration, Utc};
use companion_core::{
    AuthorityTier, ConfidenceSource, EPISTEMIC_SCHEMA_VERSION, EpistemicStatus, ExtractionMethod,
    MAX_SOURCE_QUOTE_CHARS, MemoryProvenanceRecord, PersonaId, TemporalValidityKind,
};
use uuid::Uuid;

fn base_explicit_record(now: chrono::DateTime<Utc>) -> MemoryProvenanceRecord {
    MemoryProvenanceRecord {
        schema_version: EPISTEMIC_SCHEMA_VERSION,
        fact_id: Uuid::new_v4(),
        epistemic_status: EpistemicStatus::Explicit,
        authority_tier: AuthorityTier::UserExplicit,
        confidence: Some(0.95),
        base_confidence: 0.95,
        confidence_source: ConfidenceSource::UserExplicit,
        source_conversation_id: None,
        source_message_id: None,
        source_persona_id: Some(PersonaId::new()),
        source_timestamp: Some(now),
        source_quote_or_ref: Some("Sommerfeld station now has three platforms.".into()),
        extracted_at: now,
        extraction_method: ExtractionMethod::DirectUserStatement,
        supporting_evidence_ids: vec!["msg:1".into()],
        legacy_unverified: false,
        temporal_validity_kind: TemporalValidityKind::CurrentUntilSuperseded,
        summarized_at: None,
        last_decayed_at: None,
        invalidation_reason: None,
    }
}

#[test]
fn epistemic_status_ceilings_and_authority_order_hold() {
    assert!(AuthorityTier::UserExplicit > AuthorityTier::VerifiedEvidence);
    assert!(AuthorityTier::VerifiedEvidence > AuthorityTier::AgentToolAsserted);
    assert!(AuthorityTier::AgentToolAsserted > AuthorityTier::ModelInferred);
    assert!(AuthorityTier::ModelInferred > AuthorityTier::HypotheticalSpeculative);
    assert!(AuthorityTier::HypotheticalSpeculative > AuthorityTier::LegacyUnverified);
    assert!(AuthorityTier::LegacyUnverified > AuthorityTier::Unknown);

    assert!(EpistemicStatus::Explicit.is_authoritative_for_verification());
    assert!(EpistemicStatus::Verified.is_authoritative_for_verification());
    assert!(!EpistemicStatus::Inferred.is_authoritative_for_verification());
    assert!(!EpistemicStatus::Hypothetical.is_authoritative_for_verification());
    assert!(!EpistemicStatus::Unknown.is_authoritative_for_verification());

    assert!(EpistemicStatus::Explicit.may_promote_to_knowledge());
    assert!(EpistemicStatus::Verified.may_promote_to_knowledge());
    assert!(!EpistemicStatus::Inferred.may_promote_to_knowledge());
}

#[test]
fn legacy_unverified_cannot_escalate_and_clamps_confidence() {
    let now = Utc::now();
    let mut rec = base_explicit_record(now);
    rec.legacy_unverified = true;
    rec.confidence = Some(0.99);
    rec.base_confidence = 0.99;
    rec.validate_and_normalize();

    assert_eq!(rec.epistemic_status, EpistemicStatus::Unknown);
    assert_eq!(rec.authority_tier, AuthorityTier::LegacyUnverified);
    assert_eq!(rec.confidence_source, ConfidenceSource::LegacyUnrated);
    assert!(!rec.is_authoritative_for_verification());
    assert!(rec.confidence.unwrap() <= 0.50);
    assert!(rec.base_confidence <= 0.50);

    let legacy = MemoryProvenanceRecord::legacy_unverified(
        Uuid::new_v4(),
        Some(PersonaId::new()),
        Some("turn:old".into()),
        Some(0.95),
        now,
    );
    assert_eq!(legacy.epistemic_status, EpistemicStatus::Unknown);
    assert!(legacy.source_timestamp.is_none());
    assert!(legacy.legacy_unverified);
    assert!(legacy.confidence.unwrap() <= 0.50);
}

#[test]
fn explicit_requires_nonempty_quote_and_verified_requires_supporting_ids() {
    let now = Utc::now();

    let mut exp = base_explicit_record(now);
    exp.source_quote_or_ref = Some("   ".into());
    exp.validate_and_normalize();
    assert_eq!(exp.epistemic_status, EpistemicStatus::Unknown);
    assert!(exp.legacy_unverified);

    let mut ver_with_prov = base_explicit_record(now);
    ver_with_prov.epistemic_status = EpistemicStatus::Verified;
    ver_with_prov.authority_tier = AuthorityTier::VerifiedEvidence;
    ver_with_prov.supporting_evidence_ids.clear();
    ver_with_prov.validate_and_normalize();
    assert_eq!(ver_with_prov.epistemic_status, EpistemicStatus::Inferred);
    assert!(ver_with_prov.authority_tier <= AuthorityTier::ModelInferred);

    let mut ver_no_prov = base_explicit_record(now);
    ver_no_prov.epistemic_status = EpistemicStatus::Verified;
    ver_no_prov.supporting_evidence_ids.clear();
    ver_no_prov.source_quote_or_ref = None;
    ver_no_prov.source_message_id = None;
    ver_no_prov.source_conversation_id = None;
    ver_no_prov.validate_and_normalize();
    assert_eq!(ver_no_prov.epistemic_status, EpistemicStatus::Unknown);
    assert!(ver_no_prov.legacy_unverified);
}

#[test]
fn confidence_ceilings_utf8_quote_truncation_and_supersession_rules() {
    let now = Utc::now();
    let mut inf = base_explicit_record(now);
    inf.epistemic_status = EpistemicStatus::Inferred;
    inf.authority_tier = AuthorityTier::ModelInferred;
    inf.confidence = Some(0.99);
    inf.base_confidence = f32::NAN;
    inf.supporting_evidence_ids = vec!["a".into(), "a".into(), "".into(), "b".into()];
    inf.source_quote_or_ref = Some("🦀".repeat(MAX_SOURCE_QUOTE_CHARS + 20));
    inf.validate_and_normalize();

    assert_eq!(inf.confidence, Some(0.75));
    assert_eq!(inf.base_confidence, 0.50);
    assert_eq!(inf.supporting_evidence_ids, vec!["a", "b"]);
    assert_eq!(
        inf.source_quote_or_ref.as_ref().unwrap().chars().count(),
        MAX_SOURCE_QUOTE_CHARS
    );

    let explicit = base_explicit_record(now);
    let legacy = MemoryProvenanceRecord::legacy_unverified(
        Uuid::new_v4(),
        explicit.source_persona_id,
        None,
        None,
        now - Duration::days(1),
    );
    let mut hypo = base_explicit_record(now);
    hypo.epistemic_status = EpistemicStatus::Hypothetical;
    hypo.authority_tier = AuthorityTier::HypotheticalSpeculative;

    assert!(explicit.can_supersede(&legacy, now, legacy.source_timestamp));
    assert!(!inf.can_supersede(&explicit, now, explicit.source_timestamp));
    assert!(!hypo.can_supersede(&legacy, now, legacy.source_timestamp));
    assert!(!legacy.can_supersede(&inf, now, inf.source_timestamp));
    assert!(!explicit.can_supersede(&explicit, now - Duration::seconds(5), Some(now)));
}
