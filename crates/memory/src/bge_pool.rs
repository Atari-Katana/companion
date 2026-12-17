//! Persistent safe-Rust worker pool for parallel BGE CPU linear layers.
//!
//! 1. Responsibility: Caches host CPU parallelism and reuses persistent worker threads and buffers.
//! 2. Why it exists: Eliminates per-layer `std::thread::scope` OS thread spawns and buffer churn.
//! 3. Architectural boundaries: Internal safe-Rust pool (`#![forbid(unsafe_code)]`); zero unsafe.
//! 4. Dependencies: `std::sync`, `std::thread`, `companion_core`.
//! 5. Relationships: Called by `crate::bge_math::linear_forward_into`.

use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};

use companion_core::tuning::MemoryTuning;

use crate::bge_embedder::LinearLayer;
use crate::bge_math::matmul_range_into;

static AVAILABLE_PARALLELISM: OnceLock<usize> = OnceLock::new();
static BGE_POOL: OnceLock<BgeMatmulPool> = OnceLock::new();

/// Cached execution parameters hoisted once per `embed_one` invocation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LinearExecConfig {
    pub(crate) max_threads: usize,
    pub(crate) parallel_min_out_dim: usize,
    pub(crate) parallel_min_seq_len: usize,
}

impl LinearExecConfig {
    pub(crate) fn from_tuning(mem: &MemoryTuning) -> Self {
        let max_threads = cached_parallelism().min((mem.bge_max_threads as usize).clamp(1, 16));
        Self {
            max_threads,
            parallel_min_out_dim: mem.bge_parallel_min_out_dim as usize,
            parallel_min_seq_len: mem.bge_parallel_min_seq_len as usize,
        }
    }
}

/// Returns cached `std::thread::available_parallelism()` (minimum 1).
pub(crate) fn cached_parallelism() -> usize {
    *AVAILABLE_PARALLELISM.get_or_init(|| {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
    })
}

struct WorkerTask {
    x: Arc<[f32]>,
    layer: Arc<LinearLayer>,
    seq_len: usize,
    o_start: usize,
    o_end: usize,
    buf: Vec<f32>,
}

struct WorkerResult {
    worker_idx: usize,
    o_start: usize,
    o_end: usize,
    buf: Vec<f32>,
}

struct PoolInner {
    workers: Vec<SyncSender<WorkerTask>>,
    result_rx: Receiver<WorkerResult>,
    worker_bufs: Vec<Vec<f32>>,
}

struct BgeMatmulPool {
    inner: Mutex<PoolInner>,
}

impl BgeMatmulPool {
    fn global() -> &'static Self {
        BGE_POOL.get_or_init(Self::new)
    }

    fn new() -> Self {
        let max_workers = cached_parallelism().clamp(1, 16).saturating_sub(1);
        let (result_tx, result_rx) = mpsc::sync_channel::<WorkerResult>(max_workers.max(1));
        let mut workers = Vec::with_capacity(max_workers);
        let mut worker_bufs = Vec::with_capacity(max_workers);

        for w_idx in 0..max_workers {
            let (task_tx, task_rx) = mpsc::sync_channel::<WorkerTask>(1);
            let res_tx = result_tx.clone();
            let spawn_res = std::thread::Builder::new()
                .name(format!("bge-matmul-{w_idx}"))
                .spawn(move || {
                    while let Ok(mut task) = task_rx.recv() {
                        let width = task.o_end - task.o_start;
                        let needed = task.seq_len * width;
                        if task.buf.len() < needed {
                            task.buf.resize(needed, 0.0);
                        }
                        matmul_range_into(
                            &task.x,
                            task.seq_len,
                            &task.layer,
                            task.o_start,
                            task.o_end,
                            &mut task.buf[..needed],
                            width,
                        );
                        if res_tx
                            .send(WorkerResult {
                                worker_idx: w_idx,
                                o_start: task.o_start,
                                o_end: task.o_end,
                                buf: task.buf,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            if spawn_res.is_ok() {
                workers.push(task_tx);
                worker_bufs.push(Vec::new());
            }
        }

        Self {
            inner: Mutex::new(PoolInner {
                workers,
                result_rx,
                worker_bufs,
            }),
        }
    }
}

/// Runs `x @ layer.weight^T + layer.bias` across the persistent worker pool.
pub(crate) fn parallel_linear_forward_into(
    x: &[f32],
    seq_len: usize,
    layer: &Arc<LinearLayer>,
    out: &mut [f32],
    threads: usize,
) {
    let out_dim = layer.out_dim;
    let pool = BgeMatmulPool::global();
    let mut guard = pool.inner.lock().unwrap_or_else(|e| e.into_inner());
    let active_threads = threads.min(guard.workers.len() + 1).max(1);
    if active_threads <= 1 {
        drop(guard);
        matmul_range_into(x, seq_len, layer, 0, out_dim, out, out_dim);
        return;
    }

    let chunk_rows = out_dim.div_ceil(active_threads);
    let first_end = chunk_rows.min(out_dim);
    let mut ranges = [(0_usize, 0_usize); 16];
    let mut range_count = 0_usize;
    let mut start = first_end;
    while start < out_dim {
        let end = (start + chunk_rows).min(out_dim);
        ranges[range_count] = (start, end);
        range_count += 1;
        start = end;
    }

    if range_count == 0 {
        drop(guard);
        matmul_range_into(x, seq_len, layer, 0, out_dim, out, out_dim);
        return;
    }

    let x_arc: Arc<[f32]> = Arc::from(x);
    let mut sent = 0_usize;
    let mut fallback = [(0_usize, 0_usize); 16];
    let mut fallback_count = 0_usize;

    for (w_idx, &(o_start, o_end)) in ranges[..range_count].iter().enumerate() {
        let buf = std::mem::take(&mut guard.worker_bufs[w_idx]);
        let task = WorkerTask {
            x: Arc::clone(&x_arc),
            layer: Arc::clone(layer),
            seq_len,
            o_start,
            o_end,
            buf,
        };
        match guard.workers[w_idx].send(task) {
            Ok(()) => sent += 1,
            Err(mpsc::SendError(failed)) => {
                guard.worker_bufs[w_idx] = failed.buf;
                fallback[fallback_count] = (o_start, o_end);
                fallback_count += 1;
            }
        }
    }

    // Calling thread computes chunk 0 directly into `out` while workers execute.
    matmul_range_into(&x_arc, seq_len, layer, 0, first_end, out, out_dim);

    for &(o_start, o_end) in &fallback[..fallback_count] {
        let width = o_end - o_start;
        let mut local = vec![0.0_f32; seq_len * width];
        matmul_range_into(&x_arc, seq_len, layer, o_start, o_end, &mut local, width);
        for s in 0..seq_len {
            out[s * out_dim + o_start..s * out_dim + o_end]
                .copy_from_slice(&local[s * width..(s + 1) * width]);
        }
    }

    for _ in 0..sent {
        if let Ok(res) = guard.result_rx.recv() {
            let width = res.o_end - res.o_start;
            for s in 0..seq_len {
                out[s * out_dim + res.o_start..s * out_dim + res.o_end]
                    .copy_from_slice(&res.buf[s * width..(s + 1) * width]);
            }
            guard.worker_bufs[res.worker_idx] = res.buf;
        }
    }
}
