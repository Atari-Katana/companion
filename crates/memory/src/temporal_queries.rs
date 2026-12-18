//! Safe scoped FTS5 search, as-of queries, supersession chain traversal, and fact row decoding.

use std::collections::{HashSet, VecDeque};

use chrono::{DateTime, Utc};
use companion_storage::MemoryIntegrityRepository;
use engram::{Fact, FactId, MemoryTier, Scope};
use sqlx::{Row, SqlitePool};

use crate::error::MemoryServiceError;
use crate::vector_store::scope_partition_key;

const FTS_STOPWORDS: &[&str] = &[
    "the",
    "and",
    "for",
    "with",
    "that",
    "this",
    "from",
    "does",
    "did",
    "how",
    "many",
    "what",
    "when",
    "where",
    "who",
    "which",
    "are",
    "was",
    "were",
    "has",
    "have",
    "had",
    "now",
    "currently",
    "about",
    "into",
    "your",
    "my",
];

fn build_safe_fts_expr(query: &str) -> Option<String> {
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    for raw in query.split(|c: char| !c.is_alphanumeric()) {
        let tok = raw.trim().to_ascii_lowercase();
        if tok.len() >= 2 && !FTS_STOPWORDS.contains(&tok.as_str()) && seen.insert(tok.clone()) {
            terms.push(format!("\"{tok}\""));
        }
    }
    (!terms.is_empty()).then(|| terms.join(" OR "))
}

/// Safe Companion-owned FTS5 query joining alphanumeric non-stopwords with `OR`.
pub async fn fts_search_scoped(
    pool: &SqlitePool,
    query: &str,
    scope: &Scope,
    include_historical: bool,
    top_k: usize,
) -> Result<Vec<(Fact, f64)>, MemoryServiceError> {
    if top_k == 0 {
        return Ok(Vec::new());
    }
    let Some(fts_expr) = build_safe_fts_expr(query) else {
        return Ok(Vec::new());
    };
    let hist_clause = if include_historical {
        ""
    } else {
        " AND f.invalid_at IS NULL AND f.superseded_by IS NULL"
    };
    let sql = format!(
        "SELECT f.id, f.text, f.org_id, f.agent_id, f.user_id, f.session_id, f.tier, f.category,
                f.source, f.confidence, f.valid_from, f.invalid_at, f.created_at, f.entity_refs,
                f.supersedes, f.superseded_by, f.access_count, f.last_accessed, f.metadata,
                bm25(facts_fts) AS rank
         FROM facts_fts
         INNER JOIN facts f ON f.id = facts_fts.fact_id
         WHERE facts_fts MATCH ?1 AND f.org_id = ?2 AND f.user_id IS ?3{hist_clause}
         ORDER BY rank ASC
         LIMIT ?4"
    );
    let rows = sqlx::query(&sql)
        .bind(fts_expr)
        .bind(&scope.org_id)
        .bind(scope.user_id.as_deref())
        .bind(top_k as i64)
        .fetch_all(pool)
        .await
        .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

    Ok(rows
        .iter()
        .filter_map(|row| {
            let fact = decode_fact_row(row)?;
            let rank: f64 = row.try_get("rank").unwrap_or(0.0);
            Some((fact, rank))
        })
        .collect())
}

/// Queries facts that were valid within `scope` at point-in-time `as_of`.
pub async fn recall_as_of_scoped(
    pool: &SqlitePool,
    scope: &Scope,
    query: &str,
    as_of: DateTime<Utc>,
    top_k: usize,
) -> Result<Vec<Fact>, MemoryServiceError> {
    if top_k == 0 {
        return Ok(Vec::new());
    }
    let as_of_str = as_of.to_rfc3339();
    let rows = if let Some(fts_expr) = build_safe_fts_expr(query) {
        sqlx::query(
            "SELECT f.id, f.text, f.org_id, f.agent_id, f.user_id, f.session_id, f.tier, f.category,
                    f.source, f.confidence, f.valid_from, f.invalid_at, f.created_at, f.entity_refs,
                    f.supersedes, f.superseded_by, f.access_count, f.last_accessed, f.metadata
             FROM facts_fts
             INNER JOIN facts f ON f.id = facts_fts.fact_id
             WHERE facts_fts MATCH ?1 AND f.org_id = ?2 AND f.user_id IS ?3
               AND f.valid_from <= ?4 AND (f.invalid_at IS NULL OR f.invalid_at > ?4)
             ORDER BY bm25(facts_fts) ASC, f.valid_from DESC
             LIMIT ?5",
        )
        .bind(fts_expr)
        .bind(&scope.org_id)
        .bind(scope.user_id.as_deref())
        .bind(&as_of_str)
        .bind(top_k as i64)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query(
            "SELECT id, text, org_id, agent_id, user_id, session_id, tier, category,
                    source, confidence, valid_from, invalid_at, created_at, entity_refs,
                    supersedes, superseded_by, access_count, last_accessed, metadata
             FROM facts
             WHERE org_id = ?1 AND user_id IS ?2
               AND valid_from <= ?3 AND (invalid_at IS NULL OR invalid_at > ?3)
             ORDER BY valid_from DESC
             LIMIT ?4",
        )
        .bind(&scope.org_id)
        .bind(scope.user_id.as_deref())
        .bind(&as_of_str)
        .bind(top_k as i64)
        .fetch_all(pool)
        .await
    }
    .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

    Ok(rows.iter().filter_map(decode_fact_row).collect())
}

/// Lists chronological facts matching optional query text strictly within `scope`.
pub async fn list_fact_history_scoped(
    pool: &SqlitePool,
    scope: &Scope,
    query: Option<&str>,
    limit: usize,
) -> Result<Vec<Fact>, MemoryServiceError> {
    let lim = limit.max(1) as i64;
    let fts_opt = query.and_then(build_safe_fts_expr);
    let rows = if let Some(fts_expr) = fts_opt {
        sqlx::query(
            "SELECT f.id, f.text, f.org_id, f.agent_id, f.user_id, f.session_id, f.tier, f.category,
                    f.source, f.confidence, f.valid_from, f.invalid_at, f.created_at, f.entity_refs,
                    f.supersedes, f.superseded_by, f.access_count, f.last_accessed, f.metadata
             FROM facts_fts
             INNER JOIN facts f ON f.id = facts_fts.fact_id
             WHERE facts_fts MATCH ?1 AND f.org_id = ?2 AND f.user_id IS ?3
             ORDER BY f.valid_from ASC, f.created_at ASC
             LIMIT ?4",
        )
        .bind(fts_expr)
        .bind(&scope.org_id)
        .bind(scope.user_id.as_deref())
        .bind(lim)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query(
            "SELECT id, text, org_id, agent_id, user_id, session_id, tier, category,
                    source, confidence, valid_from, invalid_at, created_at, entity_refs,
                    supersedes, superseded_by, access_count, last_accessed, metadata
             FROM facts
             WHERE org_id = ?1 AND user_id IS ?2
             ORDER BY valid_from ASC, created_at ASC
             LIMIT ?3",
        )
        .bind(&scope.org_id)
        .bind(scope.user_id.as_deref())
        .bind(lim)
        .fetch_all(pool)
        .await
    }
    .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

    Ok(rows.iter().filter_map(decode_fact_row).collect())
}

/// Walks the connected supersession chain containing `fact_id` strictly within `scope`.
pub async fn get_supersession_chain_scoped(
    pool: &SqlitePool,
    mgi_repo: &MemoryIntegrityRepository,
    scope: &Scope,
    fact_id: FactId,
) -> Result<Vec<Fact>, MemoryServiceError> {
    let scope_key = scope_partition_key(scope);
    let mut visited = HashSet::from([fact_id]);
    let mut queue = VecDeque::from([fact_id]);
    let mut collected = Vec::new();

    if let Ok(transitions) = mgi_repo
        .walk_supersession_chain(&scope_key, fact_id, 64)
        .await
    {
        for tr in transitions {
            for fid in [tr.from_fact_id, tr.to_fact_id].into_iter().flatten() {
                if visited.insert(fid) {
                    queue.push_back(fid);
                }
            }
        }
    }

    while let Some(fid) = queue.pop_front() {
        let row = sqlx::query(
            "SELECT id, text, org_id, agent_id, user_id, session_id, tier, category,
                    source, confidence, valid_from, invalid_at, created_at, entity_refs,
                    supersedes, superseded_by, access_count, last_accessed, metadata
             FROM facts WHERE id = ?1 AND org_id = ?2 AND user_id IS ?3",
        )
        .bind(fid.to_string())
        .bind(&scope.org_id)
        .bind(scope.user_id.as_deref())
        .fetch_optional(pool)
        .await
        .map_err(|e| engram::MemoryError::Database(e.to_string()))?;

        if let Some(fact) = row.as_ref().and_then(decode_fact_row) {
            if let Some(prev) = fact.supersedes
                && visited.insert(prev)
            {
                queue.push_back(prev);
            }
            if let Some(next) = fact.superseded_by
                && visited.insert(next)
            {
                queue.push_back(next);
            }
            collected.push(fact);
        }
    }

    collected.sort_by_key(|f| (f.valid_from, f.created_at));
    Ok(collected)
}

pub(crate) fn decode_fact_row(row: &sqlx::sqlite::SqliteRow) -> Option<Fact> {
    let id = row
        .try_get::<String, _>("id")
        .ok()?
        .parse::<FactId>()
        .ok()?;
    let org_id: String = row.try_get("org_id").ok()?;
    let mut scope = Scope::org(&org_id);
    scope.agent_id = row.try_get("agent_id").ok().flatten();
    scope.user_id = row.try_get("user_id").ok().flatten();
    scope.session_id = row.try_get("session_id").ok().flatten();

    let tier = match row.try_get::<String, _>("tier").ok()?.as_str() {
        "working" => MemoryTier::Working,
        "knowledge" => MemoryTier::Knowledge,
        _ => MemoryTier::Conversation,
    };
    let valid_from = DateTime::parse_from_rfc3339(&row.try_get::<String, _>("valid_from").ok()?)
        .ok()?
        .with_timezone(&Utc);
    let invalid_at = row
        .try_get::<Option<String>, _>("invalid_at")
        .ok()
        .flatten()
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|d| d.with_timezone(&Utc));
    let created_at = DateTime::parse_from_rfc3339(&row.try_get::<String, _>("created_at").ok()?)
        .ok()?
        .with_timezone(&Utc);
    let last_accessed = row
        .try_get::<Option<String>, _>("last_accessed")
        .ok()
        .flatten()
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|d| d.with_timezone(&Utc));
    let entity_refs = row
        .try_get::<String, _>("entity_refs")
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let supersedes = row
        .try_get::<Option<String>, _>("supersedes")
        .ok()
        .flatten()
        .and_then(|s| s.parse().ok());
    let superseded_by = row
        .try_get::<Option<String>, _>("superseded_by")
        .ok()
        .flatten()
        .and_then(|s| s.parse().ok());
    let metadata = row
        .try_get::<String, _>("metadata")
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    Some(Fact {
        id,
        text: row.try_get("text").ok()?,
        scope,
        tier,
        category: row.try_get("category").ok().flatten(),
        source: row.try_get("source").ok().flatten(),
        confidence: row
            .try_get::<Option<f64>, _>("confidence")
            .ok()
            .flatten()
            .map(|c| c as f32),
        valid_from,
        invalid_at,
        created_at,
        embedding: Vec::new(),
        entity_refs,
        supersedes,
        superseded_by,
        access_count: row
            .try_get::<i64, _>("access_count")
            .ok()
            .unwrap_or(0)
            .max(0) as u64,
        last_accessed,
        metadata,
    })
}
