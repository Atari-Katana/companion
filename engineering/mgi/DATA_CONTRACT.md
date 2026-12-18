# Companion MGI — Epistemic & Temporal Data Contract

## 1. Epistemic Classification (`crates/core/src/epistemic.rs`)

Epistemic classification is **strictly orthogonal** to the 7 `PersistenceCategory` routing classes (`crates/context/src/classifier.rs`).

| `EpistemicStatus` | Meaning | Confidence Ceiling | Authoritative for CoVe | Can Promote to `Knowledge` |
|---|---|---:|---|---|
| `Explicit` | Directly grounded in a verified non-hypothetical user statement (`source_quote_or_ref` verified in `user_text`) | `1.00` | Yes | Yes |
| `Verified` | Independently corroborated by reliable evidence (`library_files` hash, CoVe, tool/app state; non-empty `supporting_evidence_ids`) | `0.98` | Yes | Yes |
| `Inferred` | Derived by LLM extraction, consolidation synthesis, or unverified tool assertion | `0.75` | No | No |
| `Hypothetical` | Conditional, counterfactual, question, or speculative possibility | `0.45` | No | No |
| `Unknown` | Insufficient evidence or pre-MGI legacy record (`legacy_unverified = true`) | `0.50` | No | No |

### Authority Hierarchy (`AuthorityTier`)
1. `UserExplicit = 50`
2. `VerifiedEvidence = 40`
3. `AgentToolAsserted = 25`
4. `ModelInferred = 20`
5. `HypotheticalSpeculative = 10`
6. `LegacyUnverified = 5`
7. `Unknown = 0`

### Legacy Backfill & Non-Promotion Rules
- Pre-existing facts without recoverable provenance are backfilled idempotently on startup (`EngramMemoryService::open_with_embedder`) strictly as `epistemic_status = Unknown`, `authority_tier = LegacyUnverified (5)`, `legacy_unverified = true`, `source_timestamp = None`, `confidence <= 0.50`.
- `legacy_unverified` records are **never** mutated in place to `Explicit` or `Verified`, excluded from `Summarize`/`Reflect` inputs, and excluded from CoV proof evidence.
- `library:{rel_path}#chunk:{idx}` facts matching an ingested `library_files` row with `content_hash` recover deterministically as `Verified` / `VerifiedEvidence (40)`.

## 2. SQLite Schema (`crates/storage/migrations/008_mgi_epistemic_temporal.sql`)

Migration `008` executes in `Database::open` *before* Engram creates `facts`, so MGI tables use `scope_key` partitioning without SQL foreign keys to `facts` or `personas` (cleaned transactionally on `delete_persona` and `delete_persona_memory`):
- `engram_vectors.is_historical INTEGER NOT NULL DEFAULT 0` — separates active vs historical vectors across restarts (`vector_store_tests` remains independent of `facts`).
- `memory_fact_provenance` — `fact_id PK`, `scope_key`, `schema_version`, `epistemic_status`, `authority_tier`, `confidence`, `base_confidence`, `confidence_source`, `source_conversation_id`, `source_message_id`, `source_persona_id`, `source_timestamp`, `source_quote_or_ref`, `extracted_at`, `extraction_method`, `supporting_evidence_ids_json`, `legacy_unverified`, `temporal_validity_kind`, `summarized_at`, `last_decayed_at`, `invalidation_reason`, `updated_at`.
- `memory_evidence_links` — `(derived_fact_id, source_fact_id, scope_key, relation, created_at)` preserving N:1 provenance through consolidation/dedup.
- `memory_transitions` — `(id, scope_key, from_fact_id, to_fact_id, transition_kind, effective_at, recorded_at, actor, reason, evidence_message_id, conflict_id, metadata_json)` recording full temporal history.
- `memory_conflicts` — `(id, scope_key, fact_a_id, fact_b_id, conflict_kind, status, similarity_score, detector, reason, winning_fact_id, resolution_note, detected_at, resolved_at, updated_at)` with canonical `fact_a_id < fact_b_id` and partial unique index on open pairs per scope.
- `message_verifications` extension (`schema_version`, `epistemic_verdict`, `grounded_claim_count`, `unverified_claim_count`, `contradiction_count`) + `verification_claim_links` (`ON DELETE CASCADE` with `ON CONFLICT DO UPDATE` in `VerifyRepository::save_report`).

## 3. Temporal Supersession vs. Ambiguous Conflict Contract

- **Supersession allowed iff:** `new_prov.can_supersede(&old_prov, new_ts, old_ts)` (`!legacy_unverified`, not `Hypothetical`/`Unknown`, `new.authority_tier >= old.authority_tier`, and not backdating `new_ts < old_ts`) AND `classify_temporal_relation` detects shared entity/subject + explicit update/correction cue + matching attribute slot.
- **Atomic transaction:** Under `ScopedSqliteVectorStore::write_gate`, a single SQLite TX inserts the new `facts` row (`supersedes = old_id`), sets `invalid_at` + `superseded_by = new_id` on old `facts`, sets `engram_vectors.is_historical = 1`, updates `memory_fact_provenance`, and logs `memory_transitions` (`supersede`), then updates RAM `active_partitions` -> `historical_partitions`.
- **Ambiguous conflict:** Mutually exclusive attribute without explicit update cue (or insufficient authority) leaves both active and inserts an `open` row in `memory_conflicts` for clarification/qualification.

## 4. CoVe & Evaluation Contracts

- **6-way `ClaimVerificationOutcome` (`crates/core/src/verify.rs`):** `Supported`, `PartiallySupported`, `Unsupported`, `Contradicted`, `HistoricalNotCurrent`, `InsufficientEvidence`.
- **`VerificationStatus` (`crates/core/src/verify.rs`):** `Completed`, `FailedSafeQualified`, `SkippedNoClaims`, `Cancelled`.
- **14 MGI Evaluation Metrics (`evaluation/companion_eval/mgi_metrics.py`, reported separately under `deterministic_orchestration` vs `live_cognitive`):** `memory_extraction_precision`, `memory_extraction_recall`, `retrieval_precision`, `retrieval_recall`, `supersession_accuracy`, `temporal_consistency`, `provenance_retention`, `unsupported_autobiographical_claim_rate`, `contradiction_rate`, `inference_as_fact_rate`, `appropriate_uncertainty_rate`, `memory_grounded_answer_accuracy`, `verification_detection_rate`, `false_verification_rate`.
