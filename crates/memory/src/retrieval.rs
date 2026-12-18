//! Evidence-aware memory retrieval combining vector similarity, safe FTS5, provenance, and authority ranking.

use std::collections::{HashMap, HashSet};

use companion_core::tuning::{current_tuning, global_telemetry};
use companion_core::{EpistemicStatus, MemoryConflictRecord, MemoryProvenanceRecord, PersonaId};
use engram::{Fact, FactId, Scope, VectorFilter, VectorStore};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::epistemic::content_tokens;
use crate::error::MemoryServiceError;
use crate::service::{EngramMemoryService, library_scope, persona_scope, scope_key};
use crate::temporal_queries::{decode_fact_row, fts_search_scoped};
use crate::vector_store::{compute_norm, scope_partition_key};

/// Single retrieved memory paired with provenance, scoring components, and conflict linkage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetrievedEvidence {
    /// Retrieved Engram fact.
    pub fact: Fact,
    /// Companion MGI epistemic classification & source attribution.
    pub provenance: MemoryProvenanceRecord,
    /// Cosine similarity score in `[0.0, 1.0]`.
    pub semantic_score: f32,
    /// Normalized authority tier score in `[0.0, 1.0]`.
    pub authority_score: f32,
    /// Combined relevance + authority + lexical ranking score.
    pub combined_score: f32,
    /// True if superseded or invalidated (only placed inside `RecallBundle::historical`).
    pub is_historical: bool,
    /// True if referenced by any open conflict record.
    pub has_open_conflict: bool,
    /// Matching open conflict identifiers.
    pub conflict_ids: Vec<Uuid>,
}

/// Stratified turn retrieval result separating canonical current evidence from historical state and conflicts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecallBundle {
    /// Valid, non-superseded current evidence ranked by combined score.
    pub current: Vec<RetrievedEvidence>,
    /// Superseded/historical evidence included only when historical cues appear.
    pub historical: Vec<RetrievedEvidence>,
    /// Open unresolved conflicts in this persona scope.
    pub open_conflicts: Vec<MemoryConflictRecord>,
}

const HISTORICAL_CUES: &[&str] = &[
    "previously",
    "used to",
    "before",
    "originally",
    "history",
    "what changed",
    "earlier",
    "formerly",
    "old ",
];

/// Returns `true` when `query` explicitly asks about historical or changed state.
#[must_use]
pub fn query_asks_for_history(query: &str) -> bool {
    let lower = query.to_ascii_lowercase();
    HISTORICAL_CUES.iter().any(|c| lower.contains(c))
}

impl EngramMemoryService {
    /// Retrieves current (and optionally historical) evidence with provenance, dedup, and conflict flags.
    pub async fn recall_evidence_for_turn(
        &self,
        persona_id: PersonaId,
        query: &str,
        max_results: usize,
        include_historical_on_cue: bool,
    ) -> Result<RecallBundle, MemoryServiceError> {
        self.recall_evidence_inner(
            persona_id,
            query,
            max_results,
            include_historical_on_cue && query_asks_for_history(query),
        )
        .await
    }

    /// Retrieves current and (when `force_historical` or query cue matches) historical evidence for verification.
    pub async fn recall_evidence_for_verify(
        &self,
        persona_id: PersonaId,
        query: &str,
        max_results: usize,
        force_historical: bool,
    ) -> Result<RecallBundle, MemoryServiceError> {
        self.recall_evidence_inner(
            persona_id,
            query,
            max_results,
            force_historical || query_asks_for_history(query),
        )
        .await
    }

    async fn recall_evidence_inner(
        &self,
        persona_id: PersonaId,
        query: &str,
        max_results: usize,
        include_historical: bool,
    ) -> Result<RecallBundle, MemoryServiceError> {
        let (t0, cap) = (std::time::Instant::now(), max_results.max(1));
        let (p_scope, lib_scope) = (persona_scope(persona_id), library_scope());
        let (p_empty_res, lib_empty_res) = tokio::join!(
            self.is_scope_empty(&p_scope),
            self.is_scope_empty(&lib_scope)
        );
        let (p_empty, lib_empty) = (p_empty_res?, lib_empty_res?);
        let hist_exists = include_historical && self.has_historical_facts(&p_scope).await;
        let open_conflicts = self
            .mgi_repo
            .list_open_conflicts(&scope_key(persona_id))
            .await
            .unwrap_or_default();

        if p_empty && lib_empty && !hist_exists {
            global_telemetry().record_recall(t0.elapsed().as_secs_f64() * 1000.0, false, 0);
            return Ok(RecallBundle {
                current: Vec::new(),
                historical: Vec::new(),
                open_conflicts,
            });
        }

        let mem_cfg = current_tuning().memory.clone();
        let internal_cap = (cap * 4).clamp(24, 96);
        let min_vec_score = (mem_cfg.recall_min_score as f32).min(0.05);
        let q_vec = self.embed_single(query).await?;
        let q_norm = compute_norm(&q_vec);
        let q_tokens = content_tokens(query);

        let mut conflict_by_fact: HashMap<FactId, Vec<Uuid>> = HashMap::new();
        for c in &open_conflicts {
            conflict_by_fact.entry(c.fact_a_id).or_default().push(c.id);
            conflict_by_fact.entry(c.fact_b_id).or_default().push(c.id);
        }

        let should_scan_current = !p_empty || !lib_empty;
        let current_facts = if should_scan_current {
            self.collect_scoped_candidates(
                &p_scope,
                &lib_scope,
                p_empty,
                lib_empty,
                &q_vec,
                q_norm,
                query,
                min_vec_score,
                internal_cap,
            )
            .await?
        } else {
            Vec::new()
        };

        let current = self
            .score_and_dedup_candidates(
                current_facts,
                &p_scope,
                &lib_scope,
                &q_tokens,
                &conflict_by_fact,
                false,
                cap,
            )
            .await?;

        let historical = if include_historical {
            let hist_candidates = self
                .collect_historical_candidates(&p_scope, &q_vec, q_norm, query, internal_cap)
                .await?;
            self.score_and_dedup_candidates(
                hist_candidates,
                &p_scope,
                &lib_scope,
                &q_tokens,
                &conflict_by_fact,
                true,
                cap,
            )
            .await?
        } else {
            Vec::new()
        };

        global_telemetry().record_recall(t0.elapsed().as_secs_f64() * 1000.0, true, current.len());
        Ok(RecallBundle {
            current,
            historical,
            open_conflicts,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn collect_scoped_candidates(
        &self,
        p_scope: &Scope,
        lib_scope: &Scope,
        p_empty: bool,
        lib_empty: bool,
        q_vec: &[f32],
        q_norm: f32,
        query: &str,
        min_vec_score: f32,
        cap: usize,
    ) -> Result<Vec<(Fact, f32)>, MemoryServiceError> {
        let mut by_id: HashMap<FactId, (Option<Fact>, f32)> = HashMap::new();

        for (empty, scope) in [(p_empty, p_scope), (lib_empty, lib_scope)] {
            if empty {
                continue;
            }
            let vec_hits = self
                .vector_store
                .search(
                    q_vec,
                    &VectorFilter {
                        scope: Some(scope.clone()),
                        min_score: Some(min_vec_score),
                    },
                    cap,
                )
                .await?;
            for m in vec_hits {
                by_id
                    .entry(m.id)
                    .and_modify(|e| e.1 = e.1.max(m.score))
                    .or_insert((None, m.score));
            }
            if let Ok(fts_hits) = fts_search_scoped(self.db.pool(), query, scope, false, cap).await
            {
                for (fact, _) in fts_hits {
                    let cos = self
                        .vector_store
                        .cosine_with_stored(scope, fact.id, q_vec, q_norm)
                        .unwrap_or(0.5);
                    merge_fts_candidate(&mut by_id, fact, cos);
                }
            }
        }

        let mut out = Vec::with_capacity(by_id.len());
        let missing: Vec<(FactId, f32)> = by_id
            .iter()
            .filter_map(|(&id, (f, sim))| f.is_none().then_some((id, *sim)))
            .collect();
        for (_, (fact_opt, sim)) in by_id {
            if let Some(fact) = fact_opt
                && fact.is_valid()
                && fact.superseded_by.is_none()
                && (p_scope.contains(&fact.scope) || lib_scope.contains(&fact.scope))
            {
                out.push((fact, sim));
            }
        }
        for (fid, sim) in missing {
            if let Some(fact) = self
                .fetch_fact_scoped(fid, p_scope, Some(lib_scope))
                .await?
                && fact.is_valid()
                && fact.superseded_by.is_none()
            {
                out.push((fact, sim));
            }
        }
        Ok(out)
    }

    async fn collect_historical_candidates(
        &self,
        p_scope: &Scope,
        q_vec: &[f32],
        q_norm: f32,
        query: &str,
        cap: usize,
    ) -> Result<Vec<(Fact, f32)>, MemoryServiceError> {
        let mut by_id: HashMap<FactId, (Option<Fact>, f32)> = HashMap::new();
        let vec_hits = self
            .vector_store
            .search_historical(
                q_vec,
                &VectorFilter {
                    scope: Some(p_scope.clone()),
                    min_score: Some(0.05),
                },
                cap,
            )
            .await?;
        for m in vec_hits {
            by_id.insert(m.id, (None, m.score));
        }
        if let Ok(fts_hits) = fts_search_scoped(self.db.pool(), query, p_scope, true, cap).await {
            for (fact, _) in fts_hits {
                if !fact.is_valid() || fact.superseded_by.is_some() {
                    let cos = self
                        .vector_store
                        .cosine_with_stored(p_scope, fact.id, q_vec, q_norm)
                        .unwrap_or(0.45)
                        .max(0.45);
                    merge_fts_candidate(&mut by_id, fact, cos);
                }
            }
        }
        let mut out = Vec::with_capacity(by_id.len());
        for (fid, (fact_opt, sim)) in by_id {
            let fact = match fact_opt {
                Some(f) => Some(f),
                None => self.fetch_fact_scoped(fid, p_scope, None).await?,
            };
            if let Some(f) = fact
                && (!f.is_valid() || f.superseded_by.is_some())
                && p_scope.contains(&f.scope)
            {
                out.push((f, sim));
            }
        }
        Ok(out)
    }

    async fn has_historical_facts(&self, p_scope: &Scope) -> bool {
        if self.vector_store.historical_scope_count(p_scope) > 0 {
            return true;
        }
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM facts WHERE org_id = ?1 AND user_id IS ?2 AND (invalid_at IS NOT NULL OR superseded_by IS NOT NULL) LIMIT 1",
        )
        .bind(&p_scope.org_id)
        .bind(p_scope.user_id.as_deref())
        .fetch_one(self.db.pool())
        .await
        .unwrap_or(0)
            > 0
    }

    async fn fetch_fact_scoped(
        &self,
        fact_id: FactId,
        p_scope: &Scope,
        lib_scope: Option<&Scope>,
    ) -> Result<Option<Fact>, MemoryServiceError> {
        let row = sqlx::query(
            "SELECT id, text, org_id, agent_id, user_id, session_id, tier, category,
                    source, confidence, valid_from, invalid_at, created_at, entity_refs,
                    supersedes, superseded_by, access_count, last_accessed, metadata
             FROM facts WHERE id = ?1",
        )
        .bind(fact_id.to_string())
        .fetch_optional(self.db.pool())
        .await
        .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

        let Some(fact) = row.as_ref().and_then(decode_fact_row) else {
            return Ok(None);
        };
        let allowed =
            p_scope.contains(&fact.scope) || lib_scope.is_some_and(|l| l.contains(&fact.scope));
        Ok(allowed.then_some(fact))
    }

    #[allow(clippy::too_many_arguments)]
    async fn score_and_dedup_candidates(
        &self,
        candidates: Vec<(Fact, f32)>,
        p_scope: &Scope,
        lib_scope: &Scope,
        q_tokens: &HashSet<String>,
        conflict_by_fact: &HashMap<FactId, Vec<Uuid>>,
        is_historical: bool,
        cap: usize,
    ) -> Result<Vec<RetrievedEvidence>, MemoryServiceError> {
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let mut p_ids = Vec::new();
        let mut lib_ids = Vec::new();
        for (f, _) in &candidates {
            if lib_scope.contains(&f.scope) {
                lib_ids.push(f.id);
            } else {
                p_ids.push(f.id);
            }
        }
        let mut prov_map = self
            .mgi_repo
            .get_provenance_batch(&scope_partition_key(p_scope), &p_ids)
            .await
            .unwrap_or_default();
        if !lib_ids.is_empty()
            && let Ok(lmap) = self
                .mgi_repo
                .get_provenance_batch(&scope_partition_key(lib_scope), &lib_ids)
                .await
        {
            prov_map.extend(lmap);
        }

        let mut dedup: HashMap<String, RetrievedEvidence> = HashMap::new();
        for (fact, sem_raw) in candidates {
            let provenance = prov_map.remove(&fact.id).unwrap_or_else(|| {
                MemoryProvenanceRecord::legacy_unverified(
                    fact.id,
                    None,
                    fact.source.clone(),
                    fact.confidence,
                    fact.created_at,
                )
            });
            let norm_key = normalize_dedup_key(&fact.text);
            let f_tokens = content_tokens(&fact.text);
            let lex_overlap = if q_tokens.is_empty() {
                0.0
            } else {
                let hits = q_tokens.iter().filter(|t| f_tokens.contains(*t)).count();
                hits as f32 / q_tokens.len() as f32
            };
            let semantic_score = sem_raw.clamp(0.0, 1.0);
            let authority_score =
                (provenance.authority_tier.as_i64() as f32 / 50.0).clamp(0.0, 1.0);
            let penalty = match provenance.epistemic_status {
                EpistemicStatus::Explicit | EpistemicStatus::Verified => 0.0,
                EpistemicStatus::Inferred => 0.08,
                EpistemicStatus::Hypothetical | EpistemicStatus::Unknown => 0.18,
            };
            let combined_score =
                semantic_score * 0.65 + authority_score * 0.20 + lex_overlap * 0.15 - penalty;

            let conflict_ids = conflict_by_fact.get(&fact.id).cloned().unwrap_or_default();
            let ev = RetrievedEvidence {
                fact,
                provenance,
                semantic_score,
                authority_score,
                combined_score,
                is_historical,
                has_open_conflict: !conflict_ids.is_empty(),
                conflict_ids,
            };
            dedup
                .entry(norm_key)
                .and_modify(|cur| {
                    let replace = ev.provenance.authority_tier > cur.provenance.authority_tier
                        || (ev.provenance.authority_tier == cur.provenance.authority_tier
                            && ev.combined_score > cur.combined_score);
                    if replace {
                        *cur = ev.clone();
                    }
                })
                .or_insert(ev);
        }

        let mut ranked: Vec<RetrievedEvidence> = dedup.into_values().collect();
        ranked.sort_by(|a, b| {
            b.combined_score
                .partial_cmp(&a.combined_score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.fact.created_at.cmp(&a.fact.created_at))
                .then_with(|| a.fact.id.cmp(&b.fact.id))
        });
        ranked.truncate(cap);
        Ok(ranked)
    }
}

fn merge_fts_candidate(by_id: &mut HashMap<FactId, (Option<Fact>, f32)>, fact: Fact, score: f32) {
    by_id
        .entry(fact.id)
        .and_modify(|e| {
            if e.0.is_none() {
                e.0 = Some(fact.clone());
            }
            e.1 = e.1.max(score);
        })
        .or_insert((Some(fact), score));
}

fn normalize_dedup_key(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}
