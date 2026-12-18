//! Dual-partition search, historical flag sync, and missing-vector reconciliation helpers.

use std::collections::HashMap;

use chrono::Utc;
use engram::{
    EmbeddingProvider, FactFilter, FactId, FactStore, MemoryError, Scope, SqliteFactStore,
    VectorFilter, VectorMatch,
};
use sqlx::{Row, SqlitePool};

use crate::vector_store::{
    PartitionTables, StoredVector, compute_norm, cosine_with_precomputed_q, decode_f32_blob,
    encode_f32_blob, scope_partition_key,
};

pub(crate) async fn load_partition_tables(
    pool: &SqlitePool,
    dimensions: usize,
) -> Result<PartitionTables, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT fact_id, scope_key, embedding_blob, norm, metadata_json, is_historical FROM engram_vectors;",
    )
    .fetch_all(pool)
    .await?;

    let mut tables = PartitionTables::default();
    for row in rows {
        let fid_str: String = row.try_get("fact_id")?;
        let Ok(fact_id) = fid_str.parse::<FactId>() else {
            continue;
        };
        let scope_key: String = row.try_get("scope_key")?;
        let blob: Vec<u8> = row.try_get("embedding_blob")?;
        let norm_f64: f64 = row.try_get("norm")?;
        let meta_str: String = row.try_get("metadata_json")?;
        let is_hist: i64 = row.try_get("is_historical")?;
        let embedding = decode_f32_blob(&blob);
        if embedding.len() != dimensions {
            continue;
        }
        let metadata: serde_json::Value =
            serde_json::from_str(&meta_str).unwrap_or_else(|_| serde_json::json!({}));
        let entry = StoredVector {
            id: fact_id,
            embedding,
            norm: norm_f64 as f32,
            metadata,
        };
        let bucket_map = if is_hist != 0 {
            &mut tables.historical
        } else {
            &mut tables.active
        };
        bucket_map
            .entry(scope_key)
            .or_default()
            .insert(fact_id, entry);
    }
    Ok(tables)
}

pub(crate) fn scan_bucket<'a>(
    bucket: &'a HashMap<FactId, StoredVector>,
    query: &[f32],
    inv_q_norm: f32,
    min_score: f32,
    out: &mut Vec<(f32, &'a StoredVector)>,
) {
    for entry in bucket.values() {
        if entry.embedding.len() != query.len() {
            continue;
        }
        let score = cosine_with_precomputed_q(query, inv_q_norm, entry);
        if score >= min_score {
            out.push((score, entry));
        }
    }
}

pub(crate) fn search_partition_map(
    map: &HashMap<String, HashMap<FactId, StoredVector>>,
    query: &[f32],
    filter: &VectorFilter,
    top_k: usize,
) -> Vec<VectorMatch> {
    if top_k == 0 {
        return Vec::new();
    }
    let q_norm = compute_norm(query);
    let inv_q_norm = if q_norm > 0.0 { 1.0 / q_norm } else { 0.0 };
    let min_score = filter.min_score.unwrap_or(f32::NEG_INFINITY);

    let mut candidates: Vec<(f32, &StoredVector)> = Vec::new();
    if let Some(scope) = &filter.scope {
        if scope.user_id.is_some() {
            let key = scope_partition_key(scope);
            if let Some(bucket) = map.get(&key) {
                candidates.reserve(bucket.len());
                scan_bucket(bucket, query, inv_q_norm, min_score, &mut candidates);
            }
        } else {
            let org_prefix = format!("{}:", scope.org_id);
            for (k, bucket) in map.iter() {
                if k.starts_with(&org_prefix) {
                    scan_bucket(bucket, query, inv_q_norm, min_score, &mut candidates);
                }
            }
        }
    } else {
        for bucket in map.values() {
            scan_bucket(bucket, query, inv_q_norm, min_score, &mut candidates);
        }
    }

    let cmp = |a: &(f32, &StoredVector), b: &(f32, &StoredVector)| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.id.cmp(&b.1.id))
    };
    if candidates.len() > top_k {
        candidates.select_nth_unstable_by(top_k, cmp);
        candidates.truncate(top_k);
    }
    candidates.sort_by(cmp);

    candidates
        .into_iter()
        .map(|(score, entry)| VectorMatch {
            id: entry.id,
            score,
            metadata: entry.metadata.clone(),
        })
        .collect()
}

pub(crate) fn insert_entry_in_tables(
    tables: &mut PartitionTables,
    scope_key: &str,
    entry: StoredVector,
    is_historical: bool,
) {
    let id = entry.id;
    for bucket in tables.active.values_mut() {
        bucket.remove(&id);
    }
    for bucket in tables.historical.values_mut() {
        bucket.remove(&id);
    }
    let target = if is_historical {
        &mut tables.historical
    } else {
        &mut tables.active
    };
    target
        .entry(scope_key.to_owned())
        .or_default()
        .insert(id, entry);
}

pub(crate) fn move_entry_to_historical(
    tables: &mut PartitionTables,
    scope_key: &str,
    id: FactId,
) -> bool {
    let Some(entry) = tables
        .active
        .get_mut(scope_key)
        .and_then(|bucket| bucket.remove(&id))
    else {
        return false;
    };
    tables
        .historical
        .entry(scope_key.to_owned())
        .or_default()
        .insert(id, entry);
    true
}

pub(crate) async fn sync_historical_from_facts(
    pool: &SqlitePool,
    tables: &std::sync::RwLock<PartitionTables>,
) -> Result<usize, MemoryError> {
    let has_facts: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'facts'",
    )
    .fetch_optional(pool)
    .await
    .map_err(|e| MemoryError::Database(e.to_string()))?;
    if has_facts.is_none() {
        return Ok(0);
    }

    let rows = sqlx::query(
        "SELECT v.fact_id, v.scope_key,
                CASE WHEN f.invalid_at IS NOT NULL OR f.superseded_by IS NOT NULL THEN 1 ELSE 0 END AS should_hist,
                v.is_historical
         FROM engram_vectors v
         INNER JOIN facts f ON f.id = v.fact_id",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| MemoryError::Database(e.to_string()))?;

    let mut moved = 0_usize;
    let now_str = Utc::now().to_rfc3339();
    for row in rows {
        let fid_str: String = row
            .try_get("fact_id")
            .map_err(|e| MemoryError::Database(e.to_string()))?;
        let scope_key: String = row
            .try_get("scope_key")
            .map_err(|e| MemoryError::Database(e.to_string()))?;
        let should_hist: i64 = row
            .try_get("should_hist")
            .map_err(|e| MemoryError::Database(e.to_string()))?;
        let cur_hist: i64 = row
            .try_get("is_historical")
            .map_err(|e| MemoryError::Database(e.to_string()))?;
        if should_hist == cur_hist {
            continue;
        }
        sqlx::query(
            "UPDATE engram_vectors SET is_historical = ?1, updated_at = ?2 WHERE fact_id = ?3",
        )
        .bind(should_hist)
        .bind(&now_str)
        .bind(&fid_str)
        .execute(pool)
        .await
        .map_err(|e| MemoryError::Database(e.to_string()))?;
        if let Ok(fid) = fid_str.parse::<FactId>()
            && let Ok(mut guard) = tables.write()
        {
            if should_hist != 0 {
                if move_entry_to_historical(&mut guard, &scope_key, fid) {
                    moved += 1;
                }
            } else if let Some(entry) = guard
                .historical
                .get_mut(&scope_key)
                .and_then(|b| b.remove(&fid))
            {
                guard
                    .active
                    .entry(scope_key)
                    .or_default()
                    .insert(fid, entry);
                moved += 1;
            }
        }
    }
    Ok(moved)
}

pub(crate) async fn reconcile_vectors(
    pool: &SqlitePool,
    dimensions: usize,
    tables: &std::sync::RwLock<PartitionTables>,
    fact_store: &SqliteFactStore,
    embedder: &dyn EmbeddingProvider,
) -> Result<usize, MemoryError> {
    let mut missing = Vec::new();
    let mut offset = 0_u32;
    loop {
        let mut filter = FactFilter::new().include_invalid();
        filter.limit = 200;
        filter.offset = offset;
        let page = fact_store.list_facts(&filter).await?;
        let count = page.len();
        if let Ok(guard) = tables.read() {
            for f in page {
                let key = scope_partition_key(&f.scope);
                let in_active = guard
                    .active
                    .get(&key)
                    .is_some_and(|b| b.contains_key(&f.id));
                let in_hist = guard
                    .historical
                    .get(&key)
                    .is_some_and(|b| b.contains_key(&f.id));
                if !in_active && !in_hist {
                    missing.push(f);
                }
            }
        }
        if count < 200 {
            break;
        }
        offset = offset.saturating_add(200);
    }
    if missing.is_empty() {
        return Ok(0);
    }
    let mut indexed = 0_usize;
    for chunk in missing.chunks(64) {
        let texts: Vec<&str> = chunk.iter().map(|f| f.text.as_str()).collect();
        let vecs = embedder.embed(&texts).await?;
        for (fact, emb) in chunk.iter().zip(vecs) {
            if emb.len() != dimensions {
                continue;
            }
            let norm = compute_norm(&emb);
            let sk = scope_partition_key(&fact.scope);
            let is_hist = fact.invalid_at.is_some() || fact.superseded_by.is_some();
            let meta = serde_json::json!({ "fact_id": fact.id.to_string(), "scope_key": sk });
            let meta_json = serde_json::to_string(&meta).unwrap_or_else(|_| "{}".to_owned());
            let blob = encode_f32_blob(&emb);
            let now_str = Utc::now().to_rfc3339();
            sqlx::query(
                "INSERT INTO engram_vectors (fact_id, scope_key, org_id, user_id, embedding_blob, norm, metadata_json, is_historical, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(fact_id) DO UPDATE SET
                   scope_key = excluded.scope_key, org_id = excluded.org_id, user_id = excluded.user_id,
                   embedding_blob = excluded.embedding_blob, norm = excluded.norm,
                   metadata_json = excluded.metadata_json, is_historical = excluded.is_historical, updated_at = excluded.updated_at;",
            )
            .bind(fact.id.to_string())
            .bind(&sk)
            .bind(&fact.scope.org_id)
            .bind(fact.scope.user_id.as_deref())
            .bind(blob)
            .bind(f64::from(norm))
            .bind(meta_json)
            .bind(i64::from(is_hist))
            .bind(now_str)
            .execute(pool)
            .await
            .map_err(|e| MemoryError::Database(e.to_string()))?;

            if let Ok(mut guard) = tables.write() {
                insert_entry_in_tables(
                    &mut guard,
                    &sk,
                    StoredVector {
                        id: fact.id,
                        embedding: emb,
                        norm,
                        metadata: meta,
                    },
                    is_hist,
                );
            }
            indexed += 1;
        }
    }
    Ok(indexed)
}

pub(crate) fn count_scope_in_map(
    map: &HashMap<String, HashMap<FactId, StoredVector>>,
    scope: &Scope,
) -> usize {
    if scope.user_id.is_some() {
        let key = scope_partition_key(scope);
        map.get(&key).map_or(0, HashMap::len)
    } else {
        let org_prefix = format!("{}:", scope.org_id);
        map.iter()
            .filter(|(k, _)| k.starts_with(&org_prefix))
            .map(|(_, bucket)| bucket.len())
            .sum()
    }
}
