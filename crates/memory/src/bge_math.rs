//! Pure-safe-Rust tensor kernels for BERT/BGE CPU forward passes.
//!
//! 1. Responsibility: Implements 4-row-tiled matmul, 8-wide FMA dot product, LayerNorm, softmax, GELU, and L2 normalization.
//! 2. Why it exists: Keeps `bge_embedder.rs` cleanly under the 500-line limit.
//! 3. Architectural boundaries: Internal safe-Rust tensor helpers (`#![forbid(unsafe_code)]`).
//! 4. Dependencies: `std`, `crate::bge_pool`.
//! 5. Relationships: Called exclusively by `crate::bge_embedder` and `crate::bge_pool`.

use std::sync::Arc;

use super::bge_embedder::{LayerNormParams, LinearLayer};
use super::bge_pool::{LinearExecConfig, parallel_linear_forward_into};

/// Minimum multiply-add work (`seq_len * in_dim * out_dim`) before waking the worker pool.
/// Empirically calibrated: below ~750k FMAs, single-threaded 4-row-tiled FMA beats pool sync.
const PARALLEL_MIN_WORK: usize = 750_000;

/// Computes `out = x @ layer.weight^T + layer.bias` into pre-allocated `out`.
pub(crate) fn linear_forward_into(
    x: &[f32],
    seq_len: usize,
    layer: &Arc<LinearLayer>,
    out: &mut [f32],
    exec_cfg: LinearExecConfig,
) {
    let (in_dim, out_dim) = (layer.in_dim, layer.out_dim);
    assert_eq!(x.len(), seq_len * in_dim);
    assert_eq!(out.len(), seq_len * out_dim);

    let work = seq_len.saturating_mul(in_dim).saturating_mul(out_dim);
    if out_dim < exec_cfg.parallel_min_out_dim
        || seq_len < exec_cfg.parallel_min_seq_len
        || exec_cfg.max_threads <= 1
        || work < PARALLEL_MIN_WORK
    {
        matmul_range_into(x, seq_len, layer, 0, out_dim, out, out_dim);
        return;
    }

    let threads = exec_cfg.max_threads.min(out_dim / 64).max(1);
    if threads <= 1 {
        matmul_range_into(x, seq_len, layer, 0, out_dim, out, out_dim);
        return;
    }

    parallel_linear_forward_into(x, seq_len, layer, out, threads);
}

/// Computes output columns `o_start..o_end` for all `seq_len` rows using 4-row weight tiling.
pub(crate) fn matmul_range_into(
    x: &[f32],
    seq_len: usize,
    layer: &LinearLayer,
    o_start: usize,
    o_end: usize,
    out: &mut [f32],
    out_stride: usize,
) {
    let mut s = 0_usize;
    while s + 4 <= seq_len {
        matmul_tile_4(x, s, layer, o_start, o_end, out, out_stride);
        s += 4;
    }
    match seq_len - s {
        3 => matmul_tile_3(x, s, layer, o_start, o_end, out, out_stride),
        2 => matmul_tile_2(x, s, layer, o_start, o_end, out, out_stride),
        1 => {
            let in_dim = layer.in_dim;
            let x_row = &x[s * in_dim..(s + 1) * in_dim];
            let out_row = &mut out[s * out_stride..s * out_stride + (o_end - o_start)];
            for (local_o, o) in (o_start..o_end).enumerate() {
                let w_row = &layer.weight[o * in_dim..(o + 1) * in_dim];
                out_row[local_o] = layer.bias[o] + dot_f32(x_row, w_row);
            }
        }
        _ => {}
    }
}

#[inline]
fn matmul_tile_4(
    x: &[f32],
    s: usize,
    layer: &LinearLayer,
    o_start: usize,
    o_end: usize,
    out: &mut [f32],
    out_stride: usize,
) {
    let in_dim = layer.in_dim;
    let x0 = &x[s * in_dim..(s + 1) * in_dim];
    let x1 = &x[(s + 1) * in_dim..(s + 2) * in_dim];
    let x2 = &x[(s + 2) * in_dim..(s + 3) * in_dim];
    let x3 = &x[(s + 3) * in_dim..(s + 4) * in_dim];
    for (local_o, o) in (o_start..o_end).enumerate() {
        let w_row = &layer.weight[o * in_dim..(o + 1) * in_dim];
        let b = layer.bias[o];
        let [d0, d1, d2, d3] = dot4_f32(x0, x1, x2, x3, w_row);
        out[s * out_stride + local_o] = b + d0;
        out[(s + 1) * out_stride + local_o] = b + d1;
        out[(s + 2) * out_stride + local_o] = b + d2;
        out[(s + 3) * out_stride + local_o] = b + d3;
    }
}

#[inline]
fn matmul_tile_3(
    x: &[f32],
    s: usize,
    layer: &LinearLayer,
    o_start: usize,
    o_end: usize,
    out: &mut [f32],
    out_stride: usize,
) {
    let in_dim = layer.in_dim;
    let x0 = &x[s * in_dim..(s + 1) * in_dim];
    let x1 = &x[(s + 1) * in_dim..(s + 2) * in_dim];
    let x2 = &x[(s + 2) * in_dim..(s + 3) * in_dim];
    for (local_o, o) in (o_start..o_end).enumerate() {
        let w_row = &layer.weight[o * in_dim..(o + 1) * in_dim];
        let b = layer.bias[o];
        let [d0, d1, d2] = dot3_f32(x0, x1, x2, w_row);
        out[s * out_stride + local_o] = b + d0;
        out[(s + 1) * out_stride + local_o] = b + d1;
        out[(s + 2) * out_stride + local_o] = b + d2;
    }
}

#[inline]
fn matmul_tile_2(
    x: &[f32],
    s: usize,
    layer: &LinearLayer,
    o_start: usize,
    o_end: usize,
    out: &mut [f32],
    out_stride: usize,
) {
    let in_dim = layer.in_dim;
    let x0 = &x[s * in_dim..(s + 1) * in_dim];
    let x1 = &x[(s + 1) * in_dim..(s + 2) * in_dim];
    for (local_o, o) in (o_start..o_end).enumerate() {
        let w_row = &layer.weight[o * in_dim..(o + 1) * in_dim];
        let b = layer.bias[o];
        let [d0, d1] = dot2_f32(x0, x1, w_row);
        out[s * out_stride + local_o] = b + d0;
        out[(s + 1) * out_stride + local_o] = b + d1;
    }
}

/// Fused multiply-add when target has hardware FMA, or `a * b + c` to avoid libm `fmaf` calls.
#[inline(always)]
pub(crate) fn fmadd(a: f32, b: f32, c: f32) -> f32 {
    #[cfg(target_feature = "fma")]
    {
        a.mul_add(b, c)
    }
    #[cfg(not(target_feature = "fma"))]
    {
        a * b + c
    }
}

#[inline(always)]
fn reduce8(a: [f32; 8]) -> f32 {
    ((a[0] + a[1]) + (a[2] + a[3])) + ((a[4] + a[5]) + (a[6] + a[7]))
}

#[inline]
fn dot4_f32(x0: &[f32], x1: &[f32], x2: &[f32], x3: &[f32], w: &[f32]) -> [f32; 4] {
    let (wc, wr) = w.as_chunks::<8>();
    let (c0, r0) = x0.as_chunks::<8>();
    let (c1, r1) = x1.as_chunks::<8>();
    let (c2, r2) = x2.as_chunks::<8>();
    let (c3, r3) = x3.as_chunks::<8>();
    let (mut a0, mut a1, mut a2, mut a3) = ([0.0_f32; 8], [0.0_f32; 8], [0.0_f32; 8], [0.0_f32; 8]);
    for (wk, (k0, (k1, (k2, k3)))) in wc
        .iter()
        .zip(c0.iter().zip(c1.iter().zip(c2.iter().zip(c3.iter()))))
    {
        for i in 0..8 {
            a0[i] = fmadd(k0[i], wk[i], a0[i]);
            a1[i] = fmadd(k1[i], wk[i], a1[i]);
            a2[i] = fmadd(k2[i], wk[i], a2[i]);
            a3[i] = fmadd(k3[i], wk[i], a3[i]);
        }
    }
    let (mut s0, mut s1, mut s2, mut s3) = (reduce8(a0), reduce8(a1), reduce8(a2), reduce8(a3));
    for (wi, (y0, (y1, (y2, y3)))) in wr
        .iter()
        .zip(r0.iter().zip(r1.iter().zip(r2.iter().zip(r3.iter()))))
    {
        s0 = fmadd(*y0, *wi, s0);
        s1 = fmadd(*y1, *wi, s1);
        s2 = fmadd(*y2, *wi, s2);
        s3 = fmadd(*y3, *wi, s3);
    }
    [s0, s1, s2, s3]
}

#[inline]
fn dot3_f32(x0: &[f32], x1: &[f32], x2: &[f32], w: &[f32]) -> [f32; 3] {
    let (wc, wr) = w.as_chunks::<8>();
    let (c0, r0) = x0.as_chunks::<8>();
    let (c1, r1) = x1.as_chunks::<8>();
    let (c2, r2) = x2.as_chunks::<8>();
    let (mut a0, mut a1, mut a2) = ([0.0_f32; 8], [0.0_f32; 8], [0.0_f32; 8]);
    for (wk, (k0, (k1, k2))) in wc.iter().zip(c0.iter().zip(c1.iter().zip(c2.iter()))) {
        for i in 0..8 {
            a0[i] = fmadd(k0[i], wk[i], a0[i]);
            a1[i] = fmadd(k1[i], wk[i], a1[i]);
            a2[i] = fmadd(k2[i], wk[i], a2[i]);
        }
    }
    let (mut s0, mut s1, mut s2) = (reduce8(a0), reduce8(a1), reduce8(a2));
    for (wi, (y0, (y1, y2))) in wr.iter().zip(r0.iter().zip(r1.iter().zip(r2.iter()))) {
        s0 = fmadd(*y0, *wi, s0);
        s1 = fmadd(*y1, *wi, s1);
        s2 = fmadd(*y2, *wi, s2);
    }
    [s0, s1, s2]
}

#[inline]
fn dot2_f32(x0: &[f32], x1: &[f32], w: &[f32]) -> [f32; 2] {
    let (wc, wr) = w.as_chunks::<8>();
    let (c0, r0) = x0.as_chunks::<8>();
    let (c1, r1) = x1.as_chunks::<8>();
    let (mut a0, mut a1) = ([0.0_f32; 8], [0.0_f32; 8]);
    for (wk, (k0, k1)) in wc.iter().zip(c0.iter().zip(c1.iter())) {
        for i in 0..8 {
            a0[i] = fmadd(k0[i], wk[i], a0[i]);
            a1[i] = fmadd(k1[i], wk[i], a1[i]);
        }
    }
    let (mut s0, mut s1) = (reduce8(a0), reduce8(a1));
    for (wi, (y0, y1)) in wr.iter().zip(r0.iter().zip(r1.iter())) {
        s0 = fmadd(*y0, *wi, s0);
        s1 = fmadd(*y1, *wi, s1);
    }
    [s0, s1]
}

#[inline]
pub(crate) fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    let (mut s0, mut s1, mut s2, mut s3, mut s4, mut s5, mut s6, mut s7) = (
        0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32,
    );
    let (chunks_a, rem_a) = a.as_chunks::<8>();
    let (chunks_b, rem_b) = b.as_chunks::<8>();
    for (ca, cb) in chunks_a.iter().zip(chunks_b.iter()) {
        s0 = fmadd(ca[0], cb[0], s0);
        s1 = fmadd(ca[1], cb[1], s1);
        s2 = fmadd(ca[2], cb[2], s2);
        s3 = fmadd(ca[3], cb[3], s3);
        s4 = fmadd(ca[4], cb[4], s4);
        s5 = fmadd(ca[5], cb[5], s5);
        s6 = fmadd(ca[6], cb[6], s6);
        s7 = fmadd(ca[7], cb[7], s7);
    }
    let mut sum = ((s0 + s1) + (s2 + s3)) + ((s4 + s5) + (s6 + s7));
    for (&x, &y) in rem_a.iter().zip(rem_b.iter()) {
        sum = fmadd(x, y, sum);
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

#[inline]
pub(crate) fn gelu_inplace(values: &mut [f32]) {
    const FRAC_1_SQRT_2: f32 = std::f32::consts::FRAC_1_SQRT_2;
    for v in values.iter_mut() {
        let x = *v;
        let z = x * FRAC_1_SQRT_2;
        let az = z.abs();
        let t = 1.0_f32 / fmadd(0.327_591_1_f32, az, 1.0_f32);
        let poly = t * fmadd(
            t,
            fmadd(
                t,
                fmadd(
                    t,
                    fmadd(t, 1.061_405_4_f32, -1.453_152_f32),
                    1.421_413_8_f32,
                ),
                -0.284_496_74_f32,
            ),
            0.254_829_6_f32,
        );
        let erf_abs = 1.0_f32 - poly * (-az * az).exp();
        let erf = erf_abs.copysign(z);
        *v = 0.5_f32 * x * (1.0_f32 + erf);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn erf_f64_ref(x: f64) -> f64 {
        let sign = if x < 0.0 { -1.0 } else { 1.0 };
        let ax = x.abs();
        let t = 1.0 / (1.0 + 0.3275911 * ax);
        let poly = t
            * (0.254829592
                + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
        sign * (1.0 - poly * (-ax * ax).exp())
    }

    #[test]
    fn gelu_f32_matches_f64_reference_closely() {
        let inputs: Vec<f32> = (-400..=400).map(|i| i as f32 * 0.025).collect();
        let expected: Vec<f32> = inputs
            .iter()
            .map(|&v| {
                let x = f64::from(v);
                (0.5 * x * (1.0 + erf_f64_ref(x * std::f64::consts::FRAC_1_SQRT_2))) as f32
            })
            .collect();
        let mut actual = inputs;
        gelu_inplace(&mut actual);

        let mut max_err = 0.0_f32;
        let (mut dot, mut na, mut nb) = (0.0_f64, 0.0_f64, 0.0_f64);
        for (&a, &e) in actual.iter().zip(expected.iter()) {
            max_err = max_err.max((a - e).abs());
            dot += f64::from(a) * f64::from(e);
            na += f64::from(a).powi(2);
            nb += f64::from(e).powi(2);
        }
        let cos = dot / (na.sqrt() * nb.sqrt());
        assert!(max_err < 1e-5, "max_err = {max_err}");
        assert!(1.0 - cos < 1e-8, "cosine diff = {}", 1.0 - cos);
    }

    #[test]
    fn linear_forward_into_matches_scalar_across_tiles_and_parallel() {
        let (in_dim, out_dim) = (387, 384);
        let layer = Arc::new(LinearLayer {
            weight: (0..out_dim * in_dim)
                .map(|i| ((i % 29) as f32 - 14.0) * 0.01)
                .collect(),
            bias: (0..out_dim).map(|i| (i as f32) * 0.005 - 0.5).collect(),
            in_dim,
            out_dim,
        });
        let single_cfg = LinearExecConfig {
            max_threads: 1,
            parallel_min_out_dim: 128,
            parallel_min_seq_len: 2,
        };
        let par_cfg = LinearExecConfig {
            max_threads: 8,
            parallel_min_out_dim: 128,
            parallel_min_seq_len: 2,
        };

        for seq_len in [1, 2, 3, 4, 5, 7, 48] {
            let x: Vec<f32> = (0..seq_len * in_dim)
                .map(|i| ((i % 19) as f32 - 9.0) * 0.03)
                .collect();
            let mut expected = vec![0.0_f32; seq_len * out_dim];
            for s in 0..seq_len {
                for o in 0..out_dim {
                    let mut sum = layer.bias[o];
                    for d in 0..in_dim {
                        sum += x[s * in_dim + d] * layer.weight[o * in_dim + d];
                    }
                    expected[s * out_dim + o] = sum;
                }
            }
            let mut out_single = vec![0.0_f32; seq_len * out_dim];
            linear_forward_into(&x, seq_len, &layer, &mut out_single, single_cfg);
            let mut out_par = vec![0.0_f32; seq_len * out_dim];
            linear_forward_into(&x, seq_len, &layer, &mut out_par, par_cfg);

            for (i, (&e, (&s, &p))) in expected
                .iter()
                .zip(out_single.iter().zip(out_par.iter()))
                .enumerate()
            {
                assert!((e - s).abs() < 1e-4, "seq={seq_len} idx={i}: {e} vs {s}");
                assert!((e - p).abs() < 1e-4, "seq={seq_len} idx={i}: {e} vs {p}");
            }
        }
    }

    #[test]
    fn concurrent_parallel_matmul_has_no_deadlocks() {
        let layer = Arc::new(LinearLayer {
            weight: vec![0.01_f32; 384 * 384],
            bias: vec![0.1_f32; 384],
            in_dim: 384,
            out_dim: 384,
        });
        let x = vec![0.5_f32; 48 * 384];
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let layer = Arc::clone(&layer);
                let x = &x;
                scope.spawn(move || {
                    let mut out = vec![0.0_f32; 48 * 384];
                    for _ in 0..10 {
                        parallel_linear_forward_into(x, 48, &layer, &mut out, 6);
                    }
                    assert!((out[0] - (0.1 + 384.0 * 0.005)).abs() < 1e-3);
                });
            }
        });
    }
}
