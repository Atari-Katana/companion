//! Zero-VRAM pure-CPU deterministic lexical feature-hashing `EmbeddingProvider` (ADR-009 Option A).
//!
//! 1. Responsibility: Produces deterministic L2-normalized 256-dim vectors from words and character trigrams.
//! 2. Why it exists: Satisfies `engram::EmbeddingProvider` without loading neural weights onto GPU/RAM.
//! 3. Architectural boundaries: Pure CPU embedding implementation; zero network or model weights.
//! 4. Dependencies: `async-trait`, `jamjet-engram`.
//! 5. Relationships: Passed into `EngramMemoryService` and swappable behind `engram::EmbeddingProvider`.

use async_trait::async_trait;
use engram::{EmbeddingProvider, MemoryError};

/// Pure-CPU deterministic feature-hashing lexical embedder (256 dimensions by default).
#[derive(Debug, Clone)]
pub struct DeterministicLexicalEmbedder {
    dims: usize,
}

impl Default for DeterministicLexicalEmbedder {
    fn default() -> Self {
        Self::new(256)
    }
}

impl DeterministicLexicalEmbedder {
    /// Creates a lexical embedder producing vectors of length `dims` (minimum 32).
    #[must_use]
    pub fn new(dims: usize) -> Self {
        Self { dims: dims.max(32) }
    }

    /// Computes a deterministic L2-normalized embedding synchronously for `text`.
    #[must_use]
    pub fn embed_one(&self, text: &str) -> Vec<f32> {
        let mut vec = vec![0.0_f32; self.dims];
        let lower = text.to_lowercase();
        if lower.trim().is_empty() {
            return vec;
        }

        // Word unigrams (including 1-char tokens like "C") + Unicode char trigrams + bigrams.
        let tokens: Vec<&str> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .collect();

        for tok in &tokens {
            add_feature(&mut vec, tok.as_bytes(), 1.5);
            let chars: Vec<char> = tok.chars().collect();
            if chars.len() >= 3 {
                for tri in chars.windows(3) {
                    let mut buf = [0_u8; 12];
                    let mut len = 0;
                    for &ch in tri {
                        let encoded = ch.encode_utf8(&mut buf[len..]);
                        len += encoded.len();
                    }
                    add_feature(&mut vec, &buf[..len], 0.5);
                }
            }
        }
        for pair in tokens.windows(2) {
            let combined = format!("{} {}", pair[0], pair[1]);
            add_feature(&mut vec, combined.as_bytes(), 1.2);
        }

        let norm = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            for x in &mut vec {
                *x /= norm;
            }
        }
        vec
    }
}

fn add_feature(vec: &mut [f32], bytes: &[u8], weight: f32) {
    let h = fnv1a_64(bytes);
    let idx = (h as usize) % vec.len();
    let sign = if (h >> 63) == 0 { 1.0_f32 } else { -1.0_f32 };
    vec[idx] += sign * weight;
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[async_trait]
impl EmbeddingProvider for DeterministicLexicalEmbedder {
    async fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, MemoryError> {
        Ok(texts.iter().map(|t| self.embed_one(t)).collect())
    }

    fn dimensions(&self) -> usize {
        self.dims
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cosine(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
    }

    #[test]
    fn similar_phrases_score_higher_than_unrelated_phrases() {
        let emb = DeterministicLexicalEmbedder::default();
        let q = emb.embed_one("Rust async sqlite database");
        let related = emb.embed_one("SQLite async database in Rust");
        let unrelated = emb.embed_one("Chocolate croissant pastry recipe");
        assert!(cosine(&q, &related) > cosine(&q, &unrelated));
        assert!(cosine(&q, &related) > 0.6);
    }
}
