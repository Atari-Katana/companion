//! Persistent, strictly scope-partitioned `VectorStore` backed by SQLite `engram_vectors` (ADR-004).
//!
//! 1. Responsibility: Stores, hydrates, searches, and deletes embeddings partitioned by `Scope`.
//! 2. Why it exists: Resolves `EmbeddedVectorStore`'s lack of persistence and cross-scope leakage.
//! 3. Architectural boundaries: Infrastructure/Service adapter implementing `engram::VectorStore`.
//! 4. Dependencies: `sqlx`, `async-trait`, `chrono`, `serde_json`, `jamjet-engram`.
//! 5. Relationships: Passed into `engram::Memory::new` inside `EngramMemoryService`.

use std::collections::HashMap;
use std::sync::RwLock;

use async_trait::async_trait;
use chrono::Utc;
use engram::{
    EmbeddingProvider, FactFilter, FactId, FactStore, MemoryError, Scope, SqliteFactStore,
    VectorFilter, VectorMatch, VectorStore,
};
use sqlx::{Row, SqlitePool};
use tokio::sync::Mutex as AsyncMutex;

struct StoredVector {
    id: FactId,
    embedding: Vec<f32>,
    norm: f32,
    metadata: serde_json::Value,
}

/// Persistent SQLite-backed `VectorStore` with strict per-scope partitioning.
pub struct ScopedSqliteVectorStore {
    dimensions: usize,
    pool: SqlitePool,
    write_gate: AsyncMutex<()>,
    partitions: RwLock<HashMap<String, HashMap<FactId, StoredVector>>>,
}

impl ScopedSqliteVectorStore {
    /// Opens the vector store and hydrates existing persisted vectors from `engram_vectors`.
    pub async fn open(pool: SqlitePool, dimensions: usize) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query(
            "SELECT fact_id, scope_key, embedding_blob, norm, metadata_json FROM engram_vectors;",
        )
        .fetch_all(&pool)
        .await?;

        let mut map: HashMap<String, HashMap<FactId, StoredVector>> = HashMap::new();
        for row in rows {
            let fid_str: String = row.try_get("fact_id")?;
            let Ok(fact_id) = fid_str.parse::<FactId>() else {
                continue;
            };
            let scope_key: String = row.try_get("scope_key")?;
            let blob: Vec<u8> = row.try_get("embedding_blob")?;
            let norm_f64: f64 = row.try_get("norm")?;
            let meta_str: String = row.try_get("metadata_json")?;
            let embedding = decode_f32_blob(&blob);
            if embedding.len() != dimensions {
                continue;
            }
            let metadata: serde_json::Value =
                serde_json::from_str(&meta_str).unwrap_or_else(|_| serde_json::json!({}));
            map.entry(scope_key).or_default().insert(
                fact_id,
                StoredVector {
                    id: fact_id,
                    embedding,
                    norm: norm_f64 as f32,
                    metadata,
                },
            );
        }

        Ok(Self {
            dimensions,
            pool,
            write_gate: AsyncMutex::new(()),
            partitions: RwLock::new(map),
        })
    }

    /// Returns the total number of indexed vectors held in memory across all scopes.
    #[must_use]
    pub fn total_count(&self) -> usize {
        self.partitions
            .read()
            .map(|guard| guard.values().map(HashMap::len).sum())
            .unwrap_or(0)
    }

    /// Returns the number of indexed vectors held in memory for `scope`.
    #[must_use]
    pub fn scope_count(&self, scope: &Scope) -> usize {
        let Ok(guard) = self.partitions.read() else {
            return 0;
        };
        if scope.user_id.is_some() {
            let key = scope_partition_key(scope);
            guard.get(&key).map_or(0, HashMap::len)
        } else {
            let org_prefix = format!("{}:", scope.org_id);
            guard
                .iter()
                .filter(|(k, _)| k.starts_with(&org_prefix))
                .map(|(_, bucket)| bucket.len())
                .sum()
        }
    }

    /// Computes cosine similarity between `query` (with precomputed L2 norm `q_norm`) and the stored
    /// embedding for `id` within `scope`, returning `None` if missing or dimension-mismatched.
    #[must_use]
    pub fn cosine_with_stored(
        &self,
        scope: &Scope,
        id: FactId,
        query: &[f32],
        q_norm: f32,
    ) -> Option<f32> {
        let key = scope_partition_key(scope);
        let guard = self.partitions.read().ok()?;
        let entry = guard.get(&key)?.get(&id)?;
        if entry.embedding.len() != query.len() {
            return None;
        }
        let inv_q_norm = if q_norm > 0.0 { 1.0 / q_norm } else { 0.0 };
        Some(cosine_with_precomputed_q(query, inv_q_norm, entry))
    }

    /// Returns a cloned copy of the stored embedding vector for `id` within `scope`, if present.
    #[must_use]
    pub fn get_embedding(&self, scope: &Scope, id: FactId) -> Option<Vec<f32>> {
        let key = scope_partition_key(scope);
        let guard = self.partitions.read().ok()?;
        guard.get(&key)?.get(&id).map(|v| v.embedding.clone())
    }

    /// Re-embeds and indexes any persisted facts missing from `partitions` (e.g. dimension migration).
    pub async fn reconcile_missing_vectors(
        &self,
        fact_store: &SqliteFactStore,
        embedder: &dyn EmbeddingProvider,
    ) -> Result<usize, MemoryError> {
        let mut missing = Vec::new();
        let mut offset = 0_u32;
        loop {
            let mut filter = FactFilter::new();
            filter.limit = 200;
            filter.offset = offset;
            let page = fact_store.list_facts(&filter).await?;
            let count = page.len();
            if let Ok(guard) = self.partitions.read() {
                for f in page {
                    let key = scope_partition_key(&f.scope);
                    if !guard.get(&key).is_some_and(|b| b.contains_key(&f.id)) {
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
        let texts: Vec<&str> = missing.iter().map(|f| f.text.as_str()).collect();
        let vecs = embedder.embed(&texts).await?;
        let mut indexed = 0_usize;
        for (fact, emb) in missing.into_iter().zip(vecs) {
            let meta = serde_json::json!({
                "fact_id": fact.id.to_string(),
                "scope_key": scope_partition_key(&fact.scope),
            });
            self.upsert(fact.id, emb, meta).await?;
            indexed += 1;
        }
        Ok(indexed)
    }

    async fn resolve_scope_for_fact(
        &self,
        id: FactId,
        metadata: &serde_json::Value,
    ) -> Result<(String, String, Option<String>), MemoryError> {
        if let Some(raw_sk) = metadata
            .get("scope_key")
            .and_then(serde_json::Value::as_str)
        {
            let sk = raw_sk.trim();
            if sk.is_empty() || !sk.contains(':') {
                return Err(MemoryError::Serialization(format!(
                    "invalid scope_key '{raw_sk}' for fact {id}"
                )));
            }
            let Some((org, rest)) = sk.split_once(':') else {
                return Err(MemoryError::Serialization(format!(
                    "invalid scope_key '{raw_sk}' for fact {id}"
                )));
            };
            if org.is_empty() {
                return Err(MemoryError::Serialization(format!(
                    "invalid scope_key '{raw_sk}' missing org_id for fact {id}"
                )));
            }
            let user = (!rest.is_empty()).then(|| rest.to_owned());
            let canonical = format_scope_key(org, user.as_deref());
            return Ok((canonical, org.to_owned(), user));
        }

        let row = sqlx::query("SELECT org_id, user_id FROM facts WHERE id = ?1;")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| MemoryError::Database(e.to_string()))?;

        if let Some(r) = row {
            let org_id: String = r
                .try_get("org_id")
                .map_err(|e| MemoryError::Database(e.to_string()))?;
            let user_id: Option<String> = r
                .try_get("user_id")
                .map_err(|e| MemoryError::Database(e.to_string()))?;
            let sk = format_scope_key(&org_id, user_id.as_deref());
            Ok((sk, org_id, user_id))
        } else {
            Err(MemoryError::NotFound(format!(
                "cannot resolve scope for missing fact {id}"
            )))
        }
    }
}

/// Computes canonical partition key for an Engram [`Scope`].
#[must_use]
pub fn scope_partition_key(scope: &Scope) -> String {
    format_scope_key(&scope.org_id, scope.user_id.as_deref())
}

fn format_scope_key(org_id: &str, user_id: Option<&str>) -> String {
    match user_id {
        Some(u) if !u.is_empty() => format!("{org_id}:{u}"),
        _ => format!("{org_id}:"),
    }
}

fn encode_f32_blob(vec: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vec.len() * 4);
    for &x in vec {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

fn decode_f32_blob(blob: &[u8]) -> Vec<f32> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
        .collect()
}

fn compute_norm(v: &[f32]) -> f32 {
    crate::bge_math::dot_f32(v, v).sqrt()
}

#[inline]
fn cosine_with_precomputed_q(query: &[f32], inv_q_norm: f32, entry: &StoredVector) -> f32 {
    if inv_q_norm == 0.0 || entry.norm == 0.0 || entry.embedding.len() != query.len() {
        return 0.0;
    }
    crate::bge_math::dot_f32(query, &entry.embedding) * inv_q_norm / entry.norm
}

fn scan_bucket<'a>(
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

#[async_trait]
impl VectorStore for ScopedSqliteVectorStore {
    async fn upsert(
        &self,
        id: FactId,
        embedding: Vec<f32>,
        metadata: serde_json::Value,
    ) -> Result<(), MemoryError> {
        if embedding.len() != self.dimensions {
            return Err(MemoryError::Embedding(format!(
                "dimension mismatch: expected {}, got {}",
                self.dimensions,
                embedding.len()
            )));
        }
        let norm = compute_norm(&embedding);
        let _gate = self.write_gate.lock().await;
        let (sk, org_id, user_id) = self.resolve_scope_for_fact(id, &metadata).await?;
        let blob = encode_f32_blob(&embedding);
        let meta_json = serde_json::to_string(&metadata).unwrap_or_else(|_| "{}".to_owned());
        let now_str = Utc::now().to_rfc3339();

        sqlx::query(
            "INSERT INTO engram_vectors (fact_id, scope_key, org_id, user_id, embedding_blob, norm, metadata_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(fact_id) DO UPDATE SET
               scope_key = excluded.scope_key,
               org_id = excluded.org_id,
               user_id = excluded.user_id,
               embedding_blob = excluded.embedding_blob,
               norm = excluded.norm,
               metadata_json = excluded.metadata_json,
               updated_at = excluded.updated_at;",
        )
        .bind(id.to_string())
        .bind(&sk)
        .bind(&org_id)
        .bind(user_id.as_deref())
        .bind(blob)
        .bind(f64::from(norm))
        .bind(meta_json)
        .bind(now_str)
        .execute(&self.pool)
        .await
        .map_err(|e| MemoryError::Database(e.to_string()))?;

        let mut guard = self
            .partitions
            .write()
            .map_err(|e| MemoryError::Database(format!("vector lock poisoned: {e}")))?;
        for (existing_sk, bucket) in guard.iter_mut() {
            if existing_sk != &sk {
                bucket.remove(&id);
            }
        }
        guard.entry(sk).or_default().insert(
            id,
            StoredVector {
                id,
                embedding,
                norm,
                metadata,
            },
        );
        Ok(())
    }

    async fn search(
        &self,
        query: &[f32],
        filter: &VectorFilter,
        top_k: usize,
    ) -> Result<Vec<VectorMatch>, MemoryError> {
        if query.len() != self.dimensions {
            return Err(MemoryError::Embedding(format!(
                "query dimension mismatch: expected {}, got {}",
                self.dimensions,
                query.len()
            )));
        }
        if top_k == 0 {
            return Ok(Vec::new());
        }
        let q_norm = compute_norm(query);
        let inv_q_norm = if q_norm > 0.0 { 1.0 / q_norm } else { 0.0 };
        let min_score = filter.min_score.unwrap_or(f32::NEG_INFINITY);

        let guard = self
            .partitions
            .read()
            .map_err(|e| MemoryError::Database(format!("vector lock poisoned: {e}")))?;

        let mut candidates: Vec<(f32, &StoredVector)> = Vec::new();
        if let Some(scope) = &filter.scope {
            if scope.user_id.is_some() {
                let key = scope_partition_key(scope);
                if let Some(bucket) = guard.get(&key) {
                    candidates.reserve(bucket.len());
                    scan_bucket(bucket, query, inv_q_norm, min_score, &mut candidates);
                }
            } else {
                let org_prefix = format!("{}:", scope.org_id);
                for (k, bucket) in guard.iter() {
                    if k.starts_with(&org_prefix) {
                        scan_bucket(bucket, query, inv_q_norm, min_score, &mut candidates);
                    }
                }
            }
        } else {
            for bucket in guard.values() {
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

        Ok(candidates
            .into_iter()
            .map(|(score, entry)| VectorMatch {
                id: entry.id,
                score,
                metadata: entry.metadata.clone(),
            })
            .collect())
    }

    async fn delete(&self, id: FactId) -> Result<(), MemoryError> {
        let _gate = self.write_gate.lock().await;
        sqlx::query("DELETE FROM engram_vectors WHERE fact_id = ?1;")
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(|e| MemoryError::Database(e.to_string()))?;

        let mut guard = self
            .partitions
            .write()
            .map_err(|e| MemoryError::Database(format!("vector lock poisoned: {e}")))?;
        for bucket in guard.values_mut() {
            bucket.remove(&id);
        }
        Ok(())
    }

    async fn delete_by_scope(&self, scope: &Scope) -> Result<u64, MemoryError> {
        let _gate = self.write_gate.lock().await;
        let key = scope_partition_key(scope);
        let res = if scope.user_id.is_some() {
            sqlx::query("DELETE FROM engram_vectors WHERE scope_key = ?1;")
                .bind(&key)
                .execute(&self.pool)
                .await
        } else {
            sqlx::query("DELETE FROM engram_vectors WHERE org_id = ?1;")
                .bind(&scope.org_id)
                .execute(&self.pool)
                .await
        }
        .map_err(|e| MemoryError::Database(e.to_string()))?;

        let mut guard = self
            .partitions
            .write()
            .map_err(|e| MemoryError::Database(format!("vector lock poisoned: {e}")))?;
        if scope.user_id.is_some() {
            guard.remove(&key);
        } else {
            let prefix = format!("{}:", scope.org_id);
            guard.retain(|k, _| !k.starts_with(&prefix));
        }

        Ok(res.rows_affected())
    }
}

#[cfg(test)]
#[path = "vector_store_tests.rs"]
mod tests;
