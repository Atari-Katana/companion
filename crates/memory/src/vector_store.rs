//! Persistent, strictly scope-partitioned `VectorStore` backed by SQLite `engram_vectors` (ADR-004).
//!
//! 1. Responsibility: Stores, hydrates, searches, and deletes active & historical embeddings partitioned by `Scope`.
//! 2. Why it exists: Resolves `EmbeddedVectorStore`'s lack of persistence, cross-scope leakage, and restart resurrection.
//! 3. Architectural boundaries: Infrastructure/Service adapter implementing `engram::VectorStore`.
//! 4. Dependencies: `sqlx`, `async-trait`, `chrono`, `serde_json`, `jamjet-engram`.
//! 5. Relationships: Passed into `engram::Memory::new` inside `EngramMemoryService`.

use std::collections::HashMap;
use std::sync::RwLock;

use async_trait::async_trait;
use chrono::Utc;
use engram::{
    EmbeddingProvider, FactId, MemoryError, Scope, SqliteFactStore, VectorFilter, VectorMatch,
    VectorStore,
};
use sqlx::{Row, SqlitePool};
use tokio::sync::Mutex as AsyncMutex;

use crate::vector_store_ops::{
    count_scope_in_map, insert_entry_in_tables, load_partition_tables, move_entry_to_historical,
    reconcile_vectors, search_partition_map, sync_historical_from_facts,
};

pub(crate) struct StoredVector {
    pub(crate) id: FactId,
    pub(crate) embedding: Vec<f32>,
    pub(crate) norm: f32,
    pub(crate) metadata: serde_json::Value,
}

#[derive(Default)]
pub(crate) struct PartitionTables {
    pub(crate) active: HashMap<String, HashMap<FactId, StoredVector>>,
    pub(crate) historical: HashMap<String, HashMap<FactId, StoredVector>>,
}

/// Persistent SQLite-backed `VectorStore` with strict per-scope and active/historical partitioning.
pub struct ScopedSqliteVectorStore {
    dimensions: usize,
    pool: SqlitePool,
    write_gate: AsyncMutex<()>,
    partitions: RwLock<PartitionTables>,
}

impl ScopedSqliteVectorStore {
    /// Opens the vector store and hydrates active and historical partitions from `engram_vectors`.
    pub async fn open(pool: SqlitePool, dimensions: usize) -> Result<Self, sqlx::Error> {
        let tables = load_partition_tables(&pool, dimensions).await?;
        Ok(Self {
            dimensions,
            pool,
            write_gate: AsyncMutex::new(()),
            partitions: RwLock::new(tables),
        })
    }

    /// Returns the expected embedding vector dimensionality.
    #[must_use]
    pub const fn dimensions(&self) -> usize {
        self.dimensions
    }

    /// Exposes the async write gate for atomic SQLite + RAM partition commits.
    #[must_use]
    pub fn write_gate(&self) -> &AsyncMutex<()> {
        &self.write_gate
    }

    /// Returns the total number of active indexed vectors held in memory across all scopes.
    #[must_use]
    pub fn total_count(&self) -> usize {
        self.partitions
            .read()
            .map(|guard| guard.active.values().map(HashMap::len).sum())
            .unwrap_or(0)
    }

    /// Returns the number of active indexed vectors held in memory for `scope`.
    #[must_use]
    pub fn scope_count(&self, scope: &Scope) -> usize {
        self.partitions
            .read()
            .map(|guard| count_scope_in_map(&guard.active, scope))
            .unwrap_or(0)
    }

    /// Returns the number of historical/superseded vectors held in memory for `scope`.
    #[must_use]
    pub fn historical_scope_count(&self, scope: &Scope) -> usize {
        self.partitions
            .read()
            .map(|guard| count_scope_in_map(&guard.historical, scope))
            .unwrap_or(0)
    }

    /// Computes cosine similarity between `query` and the stored embedding for `id` within `scope`.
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
        let entry = guard
            .active
            .get(&key)
            .and_then(|b| b.get(&id))
            .or_else(|| guard.historical.get(&key).and_then(|b| b.get(&id)))?;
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
        guard
            .active
            .get(&key)
            .and_then(|b| b.get(&id))
            .or_else(|| guard.historical.get(&key).and_then(|b| b.get(&id)))
            .map(|v| v.embedding.clone())
    }

    /// Updates in-memory partitions immediately after an external SQLite commit under `write_gate`.
    pub fn insert_in_memory_after_commit(
        &self,
        scope_key: &str,
        id: FactId,
        embedding: Vec<f32>,
        metadata: serde_json::Value,
        is_historical: bool,
    ) -> Result<(), MemoryError> {
        let norm = compute_norm(&embedding);
        let mut guard = self
            .partitions
            .write()
            .map_err(|e| MemoryError::Database(format!("vector lock poisoned: {e}")))?;
        insert_entry_in_tables(
            &mut guard,
            scope_key,
            StoredVector {
                id,
                embedding,
                norm,
                metadata,
            },
            is_historical,
        );
        Ok(())
    }

    /// Moves `id` from active to historical in-memory partition after SQLite supersession commit.
    pub fn move_to_historical_in_memory(
        &self,
        scope_key: &str,
        id: FactId,
    ) -> Result<bool, MemoryError> {
        let mut guard = self
            .partitions
            .write()
            .map_err(|e| MemoryError::Database(format!("vector lock poisoned: {e}")))?;
        Ok(move_entry_to_historical(&mut guard, scope_key, id))
    }

    /// Removes all active and historical in-memory vectors belonging to `scope_key`.
    pub fn purge_scope_in_memory(&self, scope_key: &str) -> Result<(), MemoryError> {
        let mut guard = self
            .partitions
            .write()
            .map_err(|e| MemoryError::Database(format!("vector lock poisoned: {e}")))?;
        guard.active.remove(scope_key);
        guard.historical.remove(scope_key);
        Ok(())
    }

    /// Synchronizes `engram_vectors.is_historical` and RAM partitions against `facts`.
    pub async fn sync_historical_flags_from_facts(&self) -> Result<usize, MemoryError> {
        let _gate = self.write_gate.lock().await;
        sync_historical_from_facts(&self.pool, &self.partitions).await
    }

    /// Searches only the historical/superseded partition for `as_of` temporal queries.
    pub async fn search_historical(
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
        let guard = self
            .partitions
            .read()
            .map_err(|e| MemoryError::Database(format!("vector lock poisoned: {e}")))?;
        Ok(search_partition_map(
            &guard.historical,
            query,
            filter,
            top_k,
        ))
    }

    /// Re-embeds and indexes any persisted facts missing from active or historical partitions.
    pub async fn reconcile_missing_vectors(
        &self,
        fact_store: &SqliteFactStore,
        embedder: &dyn EmbeddingProvider,
    ) -> Result<usize, MemoryError> {
        let _gate = self.write_gate.lock().await;
        reconcile_vectors(
            &self.pool,
            self.dimensions,
            &self.partitions,
            fact_store,
            embedder,
        )
        .await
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
            return Ok((format_scope_key(org, user.as_deref()), org.to_owned(), user));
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

pub(crate) fn encode_f32_blob(vec: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vec.len() * 4);
    for &x in vec {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

pub(crate) fn decode_f32_blob(blob: &[u8]) -> Vec<f32> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
        .collect()
}

pub(crate) fn compute_norm(v: &[f32]) -> f32 {
    crate::bge_math::dot_f32(v, v).sqrt()
}

#[inline]
pub(crate) fn cosine_with_precomputed_q(
    query: &[f32],
    inv_q_norm: f32,
    entry: &StoredVector,
) -> f32 {
    if inv_q_norm == 0.0 || entry.norm == 0.0 || entry.embedding.len() != query.len() {
        return 0.0;
    }
    crate::bge_math::dot_f32(query, &entry.embedding) * inv_q_norm / entry.norm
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
        let is_hist = metadata
            .get("is_historical")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);

        sqlx::query(
            "INSERT INTO engram_vectors (fact_id, scope_key, org_id, user_id, embedding_blob, norm, metadata_json, is_historical, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(fact_id) DO UPDATE SET
               scope_key = excluded.scope_key,
               org_id = excluded.org_id,
               user_id = excluded.user_id,
               embedding_blob = excluded.embedding_blob,
               norm = excluded.norm,
               metadata_json = excluded.metadata_json,
               is_historical = excluded.is_historical,
               updated_at = excluded.updated_at;",
        )
        .bind(id.to_string())
        .bind(&sk)
        .bind(&org_id)
        .bind(user_id.as_deref())
        .bind(blob)
        .bind(f64::from(norm))
        .bind(meta_json)
        .bind(i64::from(is_hist))
        .bind(now_str)
        .execute(&self.pool)
        .await
        .map_err(|e| MemoryError::Database(e.to_string()))?;

        let mut guard = self
            .partitions
            .write()
            .map_err(|e| MemoryError::Database(format!("vector lock poisoned: {e}")))?;
        insert_entry_in_tables(
            &mut guard,
            &sk,
            StoredVector {
                id,
                embedding,
                norm,
                metadata,
            },
            is_hist,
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
        let guard = self
            .partitions
            .read()
            .map_err(|e| MemoryError::Database(format!("vector lock poisoned: {e}")))?;
        Ok(search_partition_map(&guard.active, query, filter, top_k))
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
        for bucket in guard.active.values_mut() {
            bucket.remove(&id);
        }
        for bucket in guard.historical.values_mut() {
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
            guard.active.remove(&key);
            guard.historical.remove(&key);
        } else {
            let prefix = format!("{}:", scope.org_id);
            guard.active.retain(|k, _| !k.starts_with(&prefix));
            guard.historical.retain(|k, _| !k.starts_with(&prefix));
        }
        Ok(res.rows_affected())
    }
}

#[cfg(test)]
#[path = "vector_store_tests.rs"]
mod tests;
