//! Bounded local microbenchmarks probing safe-Rust BGE thread scaling.

use std::time::Instant;

/// Measured local compute characteristics used by [`crate::CompanionAutotuner`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MicrobenchMetrics {
    /// Currently active `memory.bge_max_threads` measured in microseconds.
    pub current_matmul_us: f64,
    /// Fastest measured row-tiled matmul latency across candidate thread counts.
    pub best_matmul_us: f64,
    /// Empirically fastest worker thread count for representative `4x384 * 384x384` matmul.
    pub best_bge_threads: usize,
}

#[inline(always)]
fn fmadd(a: f32, b: f32, c: f32) -> f32 {
    #[cfg(target_feature = "fma")]
    {
        a.mul_add(b, c)
    }
    #[cfg(not(target_feature = "fma"))]
    {
        a * b + c
    }
}

#[inline]
fn dot_f32_8(a: &[f32], b: &[f32]) -> f32 {
    let (mut s0, mut s1, mut s2, mut s3, mut s4, mut s5, mut s6, mut s7) = (
        0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32,
    );
    let (ca, ra) = a.as_chunks::<8>();
    let (cb, rb) = b.as_chunks::<8>();
    for (xa, xb) in ca.iter().zip(cb.iter()) {
        s0 = fmadd(xa[0], xb[0], s0);
        s1 = fmadd(xa[1], xb[1], s1);
        s2 = fmadd(xa[2], xb[2], s2);
        s3 = fmadd(xa[3], xb[3], s3);
        s4 = fmadd(xa[4], xb[4], s4);
        s5 = fmadd(xa[5], xb[5], s5);
        s6 = fmadd(xa[6], xb[6], s6);
        s7 = fmadd(xa[7], xb[7], s7);
    }
    let mut sum = ((s0 + s1) + (s2 + s3)) + ((s4 + s5) + (s6 + s7));
    for (&x, &y) in ra.iter().zip(rb.iter()) {
        sum = fmadd(x, y, sum);
    }
    sum
}

fn time_tiled_matmul_us(
    threads: usize,
    seq_len: usize,
    in_dim: usize,
    out_dim: usize,
    x: &[f32],
    w: &[f32],
) -> f64 {
    let t0 = Instant::now();
    if threads <= 1 {
        let mut out = vec![0.0_f32; seq_len * out_dim];
        for s in 0..seq_len {
            let xr = &x[s * in_dim..(s + 1) * in_dim];
            for o in 0..out_dim {
                out[s * out_dim + o] = dot_f32_8(xr, &w[o * in_dim..(o + 1) * in_dim]);
            }
        }
        std::hint::black_box(&out);
    } else {
        let chunk_rows = out_dim.div_ceil(threads);
        std::thread::scope(|scope| {
            for o_start in (0..out_dim).step_by(chunk_rows) {
                let o_end = (o_start + chunk_rows).min(out_dim);
                scope.spawn(move || {
                    let mut local = vec![0.0_f32; seq_len * (o_end - o_start)];
                    for s in 0..seq_len {
                        let xr = &x[s * in_dim..(s + 1) * in_dim];
                        for (lo, o) in (o_start..o_end).enumerate() {
                            local[s * (o_end - o_start) + lo] =
                                dot_f32_8(xr, &w[o * in_dim..(o + 1) * in_dim]);
                        }
                    }
                    std::hint::black_box(local);
                });
            }
        });
    }
    t0.elapsed().as_secs_f64() * 1_000_000.0
}

/// Runs a bounded `<10ms` safe-Rust matmul probe across thread counts `1, 2, 4, 8`.
#[must_use]
pub fn run_local_microbenchmarks(current_threads: usize) -> MicrobenchMetrics {
    let max_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8);
    let mut candidates = vec![1_usize];
    for c in [2_usize, 4, 8] {
        if c <= max_cores {
            candidates.push(c);
        }
    }
    let clamped_curr = current_threads.clamp(1, max_cores);
    if !candidates.contains(&clamped_curr) {
        candidates.push(clamped_curr);
    }

    let (seq_len, in_dim, out_dim) = (4_usize, 384_usize, 384_usize);
    let x: Vec<f32> = (0..seq_len * in_dim)
        .map(|i| ((i % 23) as f32) * 0.01)
        .collect();
    let w: Vec<f32> = (0..out_dim * in_dim)
        .map(|i| ((i % 19) as f32) * 0.01)
        .collect();

    let mut best_threads = clamped_curr;
    let mut best_us = f64::INFINITY;
    let mut current_us = 0.0_f64;
    for t in candidates {
        let us = time_tiled_matmul_us(t, seq_len, in_dim, out_dim, &x, &w);
        if t == clamped_curr {
            current_us = us;
        }
        if us < best_us {
            best_us = us;
            best_threads = t;
        }
    }
    if current_us <= 0.0 {
        current_us = best_us;
    }

    MicrobenchMetrics {
        current_matmul_us: current_us,
        best_matmul_us: best_us,
        best_bge_threads: best_threads,
    }
}
