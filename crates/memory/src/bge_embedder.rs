//! Pure-Rust CPU inference for `BAAI/bge-small-en-v1.5` from HuggingFace `safetensors`.
//!
//! 1. Responsibility: Parses `config.json`, `vocab.txt`, and `model.safetensors` and runs BERT forward passes.
//! 2. Why it exists: Provides semantic neural embeddings on CPU with zero C++/Python/FFI dependencies.
//! 3. Architectural boundaries: Pure safe Rust (`#![forbid(unsafe_code)]`) implementing `engram::EmbeddingProvider`.
//! 4. Dependencies: `async-trait`, `jamjet-engram`, `serde`, `serde_json`, `tokio`, `tracing`.
//! 5. Relationships: Uses `crate::bge_tokenizer::BgeWordPieceTokenizer`; wired into `EngramMemoryService`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use engram::{EmbeddingProvider, MemoryError};
use serde::Deserialize;

use crate::bge_math::{
    add_inplace, dot_f32, fmadd, gelu_inplace, l2_normalize_inplace, layer_norm_inplace,
    linear_forward_into, softmax_inplace,
};
use crate::bge_pool::LinearExecConfig;
use crate::bge_tokenizer::BgeWordPieceTokenizer;
use crate::error::MemoryServiceError;

fn emb_err(msg: impl Into<String>) -> MemoryError {
    MemoryError::Embedding(msg.into())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
struct BgeConfig {
    hidden_size: usize,
    num_hidden_layers: usize,
    num_attention_heads: usize,
    intermediate_size: usize,
    max_position_embeddings: usize,
    type_vocab_size: usize,
    vocab_size: usize,
    layer_norm_eps: f64,
}

impl Default for BgeConfig {
    fn default() -> Self {
        Self {
            hidden_size: 384,
            num_hidden_layers: 12,
            num_attention_heads: 12,
            intermediate_size: 1536,
            max_position_embeddings: 512,
            type_vocab_size: 2,
            vocab_size: 30522,
            layer_norm_eps: 1e-12,
        }
    }
}

#[derive(Debug, Deserialize)]
struct TensorMeta {
    dtype: String,
    shape: Vec<usize>,
    data_offsets: [usize; 2],
}

#[derive(Debug)]
struct SafetensorsFile {
    bytes: Vec<u8>,
    data_start: usize,
    header: HashMap<String, serde_json::Value>,
}

impl SafetensorsFile {
    fn from_path(path: &Path) -> Result<Self, MemoryError> {
        let bytes = std::fs::read(path).map_err(|e| {
            emb_err(format!(
                "failed to read safetensors {}: {e}",
                path.display()
            ))
        })?;
        let hdr_bytes: [u8; 8] = bytes
            .get(..8)
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| emb_err("safetensors file shorter than 8-byte header"))?;
        let header_len = usize::try_from(u64::from_le_bytes(hdr_bytes))
            .map_err(|_| emb_err("safetensors header length overflow"))?;
        let data_start = 8_usize
            .checked_add(header_len)
            .filter(|&end| end <= bytes.len())
            .ok_or_else(|| emb_err("safetensors header extends past file end"))?;
        let header: HashMap<String, serde_json::Value> =
            serde_json::from_slice(&bytes[8..data_start])
                .map_err(|e| emb_err(format!("invalid safetensors header JSON: {e}")))?;
        Ok(Self {
            bytes,
            data_start,
            header,
        })
    }

    fn tensor_f32(&self, name: &str, expected_shape: &[usize]) -> Result<Vec<f32>, MemoryError> {
        let raw_meta = self
            .header
            .get(name)
            .or_else(|| self.header.get(&format!("bert.{name}")))
            .ok_or_else(|| emb_err(format!("missing tensor `{name}`")))?;
        let meta: TensorMeta = serde_json::from_value(raw_meta.clone())
            .map_err(|e| emb_err(format!("invalid metadata for `{name}`: {e}")))?;
        if meta.dtype != "F32" {
            return Err(emb_err(format!(
                "tensor `{name}` expected F32, got `{}`",
                meta.dtype
            )));
        }
        if meta.shape != expected_shape {
            return Err(emb_err(format!(
                "tensor `{name}` shape mismatch: expected {expected_shape:?}, got {:?}",
                meta.shape
            )));
        }
        let [rel_start, rel_end] = meta.data_offsets;
        let abs_start = self
            .data_start
            .checked_add(rel_start)
            .ok_or_else(|| emb_err("offset overflow"))?;
        let abs_end = self
            .data_start
            .checked_add(rel_end)
            .filter(|&end| end <= self.bytes.len() && abs_start <= end)
            .ok_or_else(|| emb_err(format!("tensor `{name}` out of bounds")))?;
        let expected_elems: usize = expected_shape.iter().product();
        let slice = &self.bytes[abs_start..abs_end];
        if slice.len() != expected_elems * 4 {
            return Err(emb_err(format!("tensor `{name}` byte size mismatch")));
        }
        Ok(slice
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect())
    }
}

#[derive(Debug)]
pub(crate) struct LinearLayer {
    pub(crate) weight: Vec<f32>,
    pub(crate) bias: Vec<f32>,
    pub(crate) in_dim: usize,
    pub(crate) out_dim: usize,
}

impl LinearLayer {
    fn load(
        st: &SafetensorsFile,
        prefix: &str,
        out_dim: usize,
        in_dim: usize,
    ) -> Result<Arc<Self>, MemoryError> {
        Ok(Arc::new(Self {
            weight: st.tensor_f32(&format!("{prefix}.weight"), &[out_dim, in_dim])?,
            bias: st.tensor_f32(&format!("{prefix}.bias"), &[out_dim])?,
            in_dim,
            out_dim,
        }))
    }
}

#[derive(Debug)]
pub(crate) struct LayerNormParams {
    pub(crate) weight: Vec<f32>,
    pub(crate) bias: Vec<f32>,
}

impl LayerNormParams {
    fn load(st: &SafetensorsFile, prefix: &str, dim: usize) -> Result<Self, MemoryError> {
        Ok(Self {
            weight: st.tensor_f32(&format!("{prefix}.weight"), &[dim])?,
            bias: st.tensor_f32(&format!("{prefix}.bias"), &[dim])?,
        })
    }
}

#[derive(Debug)]
struct BertLayer {
    query: Arc<LinearLayer>,
    key: Arc<LinearLayer>,
    value: Arc<LinearLayer>,
    attn_out: Arc<LinearLayer>,
    attn_ln: LayerNormParams,
    ffn_in: Arc<LinearLayer>,
    ffn_out: Arc<LinearLayer>,
    out_ln: LayerNormParams,
}

#[derive(Debug)]
struct BgeModelInner {
    config: BgeConfig,
    tokenizer: BgeWordPieceTokenizer,
    word_embeddings: Vec<f32>,
    position_embeddings: Vec<f32>,
    token_type_zero: Vec<f32>,
    emb_ln: LayerNormParams,
    layers: Vec<BertLayer>,
}

/// Pure-Rust CPU `EmbeddingProvider` for `BAAI/bge-small-en-v1.5` (384-dim CLS+L2).
#[derive(Debug, Clone)]
pub struct BgeSmallEmbedder {
    inner: Arc<BgeModelInner>,
}

impl BgeSmallEmbedder {
    /// Loads a BERT/`bge-small-en-v1.5` model from a directory containing
    /// `vocab.txt`, `model.safetensors`, and optional `config.json`.
    pub fn from_dir(dir: &Path) -> Result<Self, MemoryServiceError> {
        let config_path = dir.join("config.json");
        let config: BgeConfig = if config_path.exists() {
            let raw = std::fs::read_to_string(&config_path).map_err(|e| {
                emb_err(format!(
                    "failed to read config {}: {e}",
                    config_path.display()
                ))
            })?;
            serde_json::from_str(&raw)
                .map_err(|e| emb_err(format!("invalid config {}: {e}", config_path.display())))?
        } else {
            BgeConfig::default()
        };

        validate_config(&config)?;
        let tokenizer = BgeWordPieceTokenizer::from_vocab_file(&dir.join("vocab.txt"))?;
        let st = SafetensorsFile::from_path(&dir.join("model.safetensors"))?;

        let h = config.hidden_size;
        let inter = config.intermediate_size;
        let word_embeddings =
            st.tensor_f32("embeddings.word_embeddings.weight", &[config.vocab_size, h])?;
        let position_embeddings = st.tensor_f32(
            "embeddings.position_embeddings.weight",
            &[config.max_position_embeddings, h],
        )?;
        let token_type_all = st.tensor_f32(
            "embeddings.token_type_embeddings.weight",
            &[config.type_vocab_size, h],
        )?;
        let token_type_zero = token_type_all[..h].to_vec();
        let emb_ln = LayerNormParams::load(&st, "embeddings.LayerNorm", h)?;

        let mut layers = Vec::with_capacity(config.num_hidden_layers);
        for i in 0..config.num_hidden_layers {
            let p = format!("encoder.layer.{i}");
            layers.push(BertLayer {
                query: LinearLayer::load(&st, &format!("{p}.attention.self.query"), h, h)?,
                key: LinearLayer::load(&st, &format!("{p}.attention.self.key"), h, h)?,
                value: LinearLayer::load(&st, &format!("{p}.attention.self.value"), h, h)?,
                attn_out: LinearLayer::load(&st, &format!("{p}.attention.output.dense"), h, h)?,
                attn_ln: LayerNormParams::load(&st, &format!("{p}.attention.output.LayerNorm"), h)?,
                ffn_in: LinearLayer::load(&st, &format!("{p}.intermediate.dense"), inter, h)?,
                ffn_out: LinearLayer::load(&st, &format!("{p}.output.dense"), h, inter)?,
                out_ln: LayerNormParams::load(&st, &format!("{p}.output.LayerNorm"), h)?,
            });
        }

        tracing::info!(dir = %dir.display(), hidden_size = h, layers = config.num_hidden_layers, "loaded pure-Rust BGE embedder");
        Ok(Self {
            inner: Arc::new(BgeModelInner {
                config,
                tokenizer,
                word_embeddings,
                position_embeddings,
                token_type_zero,
                emb_ln,
                layers,
            }),
        })
    }

    /// Discovers a locally cached `BAAI/bge-small-en-v1.5` model directory.
    ///
    /// Checks `COMPANION_EMBEDDING_MODEL_DIR` first (when set and non-empty),
    /// then scans `~/.cache/huggingface/hub/models--BAAI--bge-small-en-v1.5/snapshots/`.
    #[must_use]
    pub fn discover_cached() -> Option<Self> {
        if let Some(dir) =
            std::env::var_os("COMPANION_EMBEDDING_MODEL_DIR").filter(|v| !v.is_empty())
        {
            return Self::from_dir(&PathBuf::from(dir)).ok();
        }

        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
        let snapshots_dir = PathBuf::from(home)
            .join(".cache/huggingface/hub/models--BAAI--bge-small-en-v1.5/snapshots");
        let mut candidates: Vec<PathBuf> = std::fs::read_dir(&snapshots_dir)
            .ok()?
            .filter_map(|e| e.ok().map(|ent| ent.path()))
            .filter(|p| p.join("vocab.txt").is_file() && p.join("model.safetensors").is_file())
            .collect();
        candidates.sort();
        candidates
            .into_iter()
            .find_map(|dir| Self::from_dir(&dir).ok())
    }

    /// Computes a normalized CLS embedding synchronously for a single input string.
    pub fn embed_one(&self, text: &str) -> Result<Vec<f32>, MemoryError> {
        let t0 = std::time::Instant::now();
        let model = &self.inner;
        let h = model.config.hidden_size;
        let inter_dim = model.config.intermediate_size;
        let (max_len, exec_cfg) = {
            let tuning = companion_core::tuning::current_tuning();
            let mem = &tuning.memory;
            let max_len =
                (mem.bge_max_seq_len as usize).clamp(1, model.config.max_position_embeddings);
            let exec_cfg = LinearExecConfig::from_tuning(mem);
            (max_len, exec_cfg)
        };
        let ids = model.tokenizer.encode(text, max_len);
        let seq_len = ids.len();
        if seq_len == 0 {
            return Err(emb_err("encoded sequence is empty"));
        }

        let mut hidden = vec![0.0_f32; seq_len * h];
        let unk = model.tokenizer.unk_id() as usize;
        for (pos, &tok_id) in ids.iter().enumerate() {
            let tid = if (tok_id as usize) < model.config.vocab_size {
                tok_id as usize
            } else {
                unk.min(model.config.vocab_size - 1)
            };
            let (w_off, p_off, out_off) = (tid * h, pos * h, pos * h);
            for d in 0..h {
                hidden[out_off + d] = model.word_embeddings[w_off + d]
                    + model.position_embeddings[p_off + d]
                    + model.token_type_zero[d];
            }
        }
        layer_norm_inplace(
            &mut hidden,
            seq_len,
            h,
            &model.emb_ln,
            model.config.layer_norm_eps,
        );

        let num_heads = model.config.num_attention_heads;
        let head_dim = h / num_heads;
        let scale = 1.0 / (head_dim as f32).sqrt();

        // Pre-allocate scratch buffers once and reuse across all transformer layers.
        let mut q = vec![0.0_f32; seq_len * h];
        let mut k = vec![0.0_f32; seq_len * h];
        let mut v = vec![0.0_f32; seq_len * h];
        let mut attn = vec![0.0_f32; seq_len * h];
        let mut scores = vec![0.0_f32; seq_len];
        let mut proj = vec![0.0_f32; seq_len * h];
        let mut inter = vec![0.0_f32; seq_len * inter_dim];
        let mut ffn_out = vec![0.0_f32; seq_len * h];

        for layer in &model.layers {
            linear_forward_into(&hidden, seq_len, &layer.query, &mut q, exec_cfg);
            linear_forward_into(&hidden, seq_len, &layer.key, &mut k, exec_cfg);
            linear_forward_into(&hidden, seq_len, &layer.value, &mut v, exec_cfg);

            for head in 0..num_heads {
                let off = head * head_dim;
                for i in 0..seq_len {
                    let q_i = &q[i * h + off..i * h + off + head_dim];
                    for (j, score_j) in scores.iter_mut().enumerate().take(seq_len) {
                        *score_j = dot_f32(q_i, &k[j * h + off..j * h + off + head_dim]) * scale;
                    }
                    softmax_inplace(&mut scores);
                    let out_i = &mut attn[i * h + off..i * h + off + head_dim];
                    out_i.fill(0.0);
                    for (j, &prob) in scores.iter().enumerate() {
                        let v_j = &v[j * h + off..j * h + off + head_dim];
                        for (dst, &src) in out_i.iter_mut().zip(v_j.iter()) {
                            *dst = fmadd(prob, src, *dst);
                        }
                    }
                }
            }

            linear_forward_into(&attn, seq_len, &layer.attn_out, &mut proj, exec_cfg);
            add_inplace(&mut hidden, &proj);
            layer_norm_inplace(
                &mut hidden,
                seq_len,
                h,
                &layer.attn_ln,
                model.config.layer_norm_eps,
            );

            linear_forward_into(&hidden, seq_len, &layer.ffn_in, &mut inter, exec_cfg);
            gelu_inplace(&mut inter);
            linear_forward_into(&inter, seq_len, &layer.ffn_out, &mut ffn_out, exec_cfg);
            add_inplace(&mut hidden, &ffn_out);
            layer_norm_inplace(
                &mut hidden,
                seq_len,
                h,
                &layer.out_ln,
                model.config.layer_norm_eps,
            );
        }

        let mut cls = hidden[..h].to_vec();
        l2_normalize_inplace(&mut cls);
        companion_core::tuning::global_telemetry()
            .record_embed(t0.elapsed().as_secs_f64() * 1000.0);
        Ok(cls)
    }

    /// Computes normalized CLS embeddings synchronously for a slice of texts.
    pub fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, MemoryError> {
        texts.iter().map(|&t| self.embed_one(t)).collect()
    }
}

#[async_trait]
impl EmbeddingProvider for BgeSmallEmbedder {
    async fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, MemoryError> {
        let model = self.clone();
        let owned: Vec<String> = texts.iter().map(|s| (*s).to_string()).collect();
        tokio::task::spawn_blocking(move || {
            let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
            model.embed_batch(&refs)
        })
        .await
        .map_err(|e| emb_err(format!("embedding task join error: {e}")))?
    }

    fn dimensions(&self) -> usize {
        self.inner.config.hidden_size
    }
}

fn validate_config(cfg: &BgeConfig) -> Result<(), MemoryError> {
    if cfg.hidden_size == 0
        || cfg.num_attention_heads == 0
        || !cfg.hidden_size.is_multiple_of(cfg.num_attention_heads)
        || cfg.max_position_embeddings == 0
        || cfg.vocab_size == 0
        || cfg.type_vocab_size == 0
    {
        return Err(emb_err("invalid BERT config dimensions"));
    }
    Ok(())
}
