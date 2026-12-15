//! Pure-safe-Rust tensor kernels for BERT/BGE CPU forward passes.
//!
//! 1. Responsibility: Implements row-tiled matmul, dot product, LayerNorm, softmax, GELU, and L2 normalization.
//! 2. Why it exists: Keeps `bge_embedder.rs` cleanly under the 500-line limit.
//! 3. Architectural boundaries: Internal safe-Rust tensor helpers (`#![forbid(unsafe_code)]`).
//! 4. Dependencies: `std`.
//! 5. Relationships: Called exclusively by `crate::bge_embedder`.

use super::bge_embedder::{LayerNormParams, LinearLayer};

pub(crate) fn linear_forward(x: &[f32], seq_len: usize, layer: &LinearLayer) -> Vec<f32> {
    let mem_cfg = companion_core::tuning::current_tuning().memory.clone();
    let (in_dim, out_dim) = (layer.in_dim, layer.out_dim);
    let mut out = vec![0.0_f32; seq_len * out_dim];
    let max_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min((mem_cfg.bge_max_threads as usize).clamp(1, 16));

    if out_dim < mem_cfg.bge_parallel_min_out_dim as usize
        || seq_len < mem_cfg.bge_parallel_min_seq_len as usize
        || max_threads <= 1
    {
        for s in 0..seq_len {
            let x_row = &x[s * in_dim..(s + 1) * in_dim];
            let out_row = &mut out[s * out_dim..(s + 1) * out_dim];
            for (o, out_val) in out_row.iter_mut().enumerate().take(out_dim) {
                *out_val =
                    layer.bias[o] + dot_f32(x_row, &layer.weight[o * in_dim..(o + 1) * in_dim]);
            }
        }
        return out;
    }

    let threads = max_threads.min(out_dim / 64).max(1);
    let chunk_rows = out_dim.div_ceil(threads);
    let chunks: Vec<Vec<f32>> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(threads);
        for o_start in (0..out_dim).step_by(chunk_rows) {
            let o_end = (o_start + chunk_rows).min(out_dim);
            let width = o_end - o_start;
            handles.push(scope.spawn(move || {
                let mut local = vec![0.0_f32; seq_len * width];
                for s in 0..seq_len {
                    let x_row = &x[s * in_dim..(s + 1) * in_dim];
                    let l_row = &mut local[s * width..(s + 1) * width];
                    for (local_o, o) in (o_start..o_end).enumerate() {
                        l_row[local_o] = layer.bias[o]
                            + dot_f32(x_row, &layer.weight[o * in_dim..(o + 1) * in_dim]);
                    }
                }
                local
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().expect("matmul worker panicked"))
            .collect()
    });

    for (chunk_idx, local) in chunks.iter().enumerate() {
        let o_start = chunk_idx * chunk_rows;
        let o_end = (o_start + chunk_rows).min(out_dim);
        let width = o_end - o_start;
        for s in 0..seq_len {
            out[s * out_dim + o_start..s * out_dim + o_end]
                .copy_from_slice(&local[s * width..(s + 1) * width]);
        }
    }
    out
}

#[inline]
pub(crate) fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    let (mut s0, mut s1, mut s2, mut s3) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    let (chunks_a, rem_a) = a.as_chunks::<4>();
    let (chunks_b, rem_b) = b.as_chunks::<4>();
    for (ca, cb) in chunks_a.iter().zip(chunks_b.iter()) {
        s0 += ca[0] * cb[0];
        s1 += ca[1] * cb[1];
        s2 += ca[2] * cb[2];
        s3 += ca[3] * cb[3];
    }
    let mut sum = (s0 + s1) + (s2 + s3);
    for (&x, &y) in rem_a.iter().zip(rem_b.iter()) {
        sum += x * y;
    }
    sum
}

pub(crate) fn add_inplace(dst: &mut [f32], src: &[f32]) {
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d += s;
    }
}

pub(crate) fn layer_norm_inplace(
    data: &mut [f32],
    seq_len: usize,
    dim: usize,
    params: &LayerNormParams,
    eps: f64,
) {
    let dim_f = dim as f64;
    for s in 0..seq_len {
        let row = &mut data[s * dim..(s + 1) * dim];
        let mean = row.iter().map(|&v| f64::from(v)).sum::<f64>() / dim_f;
        let var = row
            .iter()
            .map(|&v| (f64::from(v) - mean).powi(2))
            .sum::<f64>()
            / dim_f;
        let inv_std = 1.0 / (var + eps).sqrt();
        for (i, val) in row.iter_mut().enumerate().take(dim) {
            let norm = (f64::from(*val) - mean) * inv_std;
            *val = (norm * f64::from(params.weight[i]) + f64::from(params.bias[i])) as f32;
        }
    }
}

pub(crate) fn softmax_inplace(scores: &mut [f32]) {
    let max_val = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut sum = 0.0_f32;
    for s in scores.iter_mut() {
        *s = (*s - max_val).exp();
        sum += *s;
    }
    if sum > 0.0 {
        let inv = 1.0 / sum;
        for s in scores.iter_mut() {
            *s *= inv;
        }
    }
}

pub(crate) fn gelu_inplace(values: &mut [f32]) {
    for v in values.iter_mut() {
        let x = f64::from(*v);
        *v = (0.5 * x * (1.0 + erf_f64(x * std::f64::consts::FRAC_1_SQRT_2))) as f32;
    }
}

fn erf_f64(x: f64) -> f64 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.3275911 * ax);
    let poly = t
        * (0.254829592
            + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    sign * (1.0 - poly * (-ax * ax).exp())
}

pub(crate) fn l2_normalize_inplace(vec: &mut [f32]) {
    let norm = vec
        .iter()
        .map(|&v| f64::from(v).powi(2))
        .sum::<f64>()
        .sqrt();
    if norm > 0.0 {
        let inv = (1.0 / norm) as f32;
        for v in vec.iter_mut() {
            *v *= inv;
        }
    }
}
