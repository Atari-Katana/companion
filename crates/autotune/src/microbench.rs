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

#[inline]
fn dot_f32_4(a: &[f32], b: &[f32]) -> f32 {
    let (mut s0, mut s1, mut s2, mut s3) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    let (ca, ra) = a.as_chunks::<4>();
    let (cb, rb) = b.as_chunks::<4>();
    for (xa, xb) in ca.iter().zip(cb.iter()) {
        s0 += xa[0] * xb[0];
        s1 += xa[1] * xb[1];
        s2 += xa[2] * xb[2];
        s3 += xa[3] * xb[3];
    }
    let mut sum = (s0 + s1) + (s2 + s3);
    for (&x, &y) in ra.iter().zip(rb.iter()) {
        sum += x * y;
    }
    sum
}

fn time_tiled_matmul_us(threads: usize, seq_len: usize, in_dim: usize, out_dim: usize) -> f64 {
    let x: Vec<f32> = (0..seq_len * in_dim)
        .map(|i| ((i % 23) as f32) * 0.01)
        .collect();
    let w: Vec<f32> = (0..out_dim * in_dim)
        .map(|i| ((i % 19) as f32) * 0.01)
        .collect();
    let t0 = Instant::now();
    if threads <= 1 {
        let mut out = vec![0.0_f32; seq_len * out_dim];
        for s in 0..seq_len {
            let xr = &x[s * in_dim..(s + 1) * in_dim];
            for o in 0..out_dim {
                out[s * out_dim + o] = dot_f32_4(xr, &w[o * in_dim..(o + 1) * in_dim]);
            }
        }
        std::hint::black_box(&out);
    } else {
        let chunk_rows = out_dim.div_ceil(threads);
        std::thread::scope(|scope| {
            for o_start in (0..out_dim).step_by(chunk_rows) {
                let o_end = (o_start + chunk_rows).min(out_dim);
                let x_ref = &x;
                let w_ref = &w;
                scope.spawn(move || {
                    let mut local = vec![0.0_f32; seq_len * (o_end - o_start)];
                    for s in 0..seq_len {
                        let xr = &x_ref[s * in_dim..(s + 1) * in_dim];
                        for (lo, o) in (o_start..o_end).enumerate() {
                            local[s * (o_end - o_start) + lo] =
                                dot_f32_4(xr, &w_ref[o * in_dim..(o + 1) * in_dim]);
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

    let mut best_threads = clamped_curr;
    let mut best_us = f64::INFINITY;
    let mut current_us = 0.0_f64;
    for t in candidates {
        let us = time_tiled_matmul_us(t, 4, 384, 384);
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
