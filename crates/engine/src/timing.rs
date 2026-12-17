//! Low-overhead monotonic streaming timing sink for request/SSE lifecycle instrumentation.
//!
//! 1. Responsibility: Captures exact monotonic nanosecond boundaries from HTTP body serialization through SSE completion.
//! 2. Why it exists: Separates server-side prefill & inter-token generation timing from Companion SSE parse/forwarding overhead.
//! 3. Architectural boundaries: Engine transport helper; uses `std::time::Instant` and std sync primitives only.
//! 4. Dependencies: `companion_core::perf`, `std::sync`.
//! 5. Relationships: Created optionally by `app::turn_runner`, populated by `client.rs` and `sse.rs`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use companion_core::perf::{LifecycleStage, StageTiming, offset_ns};

/// Snapshot of captured transport and SSE streaming timestamps for one chat stream.
#[derive(Debug, Clone, Default)]
pub struct StreamTimingSnapshot {
    /// Prompt serialization start (`ns` relative to `t0`).
    pub serialize_start_ns: u64,
    /// Prompt serialization completion (`ns` relative to `t0`).
    pub serialize_end_ns: u64,
    /// HTTP dispatch start (`ns` relative to `t0`).
    pub dispatch_start_ns: u64,
    /// HTTP response headers received (`ns` relative to `t0`).
    pub headers_recv_ns: u64,
    /// Whether an existing HTTP pool connection was likely reused.
    pub connection_reused: bool,
    /// First non-empty content/reasoning delta emitted from SSE loop (`ns` relative to `t0`).
    pub first_token_receipt_ns: Option<u64>,
    /// Final stream termination timestamp (`ns` relative to `t0`).
    pub completion_ns: Option<u64>,
    /// Stream succeeded cleanly without cancellation or parse error.
    pub completed_ok: bool,
    /// Stream observed cancellation.
    pub cancelled: bool,
    /// Server socket read inter-arrival intervals (`µs`) across emitted chunks.
    pub server_itl_us: Vec<u32>,
    /// SSE JSON parse + reasoning parser + channel dispatch overhead per chunk (`µs`).
    pub engine_overhead_us: Vec<u32>,
}

/// Shared monotonic timing sink attached to `DreadnoughtClient::chat_stream_with_timing`.
#[derive(Debug)]
pub struct StreamTimingSink {
    t0: Instant,
    serialize_start_ns: AtomicU64,
    serialize_end_ns: AtomicU64,
    dispatch_start_ns: AtomicU64,
    headers_recv_ns: AtomicU64,
    connection_reused: AtomicBool,
    inner: Mutex<StreamLoopSamples>,
}

#[derive(Debug, Default)]
struct StreamLoopSamples {
    first_token_receipt_ns: Option<u64>,
    prev_chunk_recv: Option<Instant>,
    completion_ns: Option<u64>,
    completed_ok: bool,
    cancelled: bool,
    server_itl_us: Vec<u32>,
    engine_overhead_us: Vec<u32>,
}

impl StreamTimingSink {
    /// Creates a new timing sink anchored to the turn's monotonic start `t0`.
    #[must_use]
    pub fn new(t0: Instant) -> Self {
        Self {
            t0,
            serialize_start_ns: AtomicU64::new(0),
            serialize_end_ns: AtomicU64::new(0),
            dispatch_start_ns: AtomicU64::new(0),
            headers_recv_ns: AtomicU64::new(0),
            connection_reused: AtomicBool::new(false),
            inner: Mutex::new(StreamLoopSamples::default()),
        }
    }

    /// Marks start and end of wire JSON payload serialization.
    pub fn record_serialization(&self, start: Instant, end: Instant) {
        self.serialize_start_ns
            .store(offset_ns(self.t0, start), Ordering::Relaxed);
        self.serialize_end_ns
            .store(offset_ns(self.t0, end), Ordering::Relaxed);
    }

    /// Marks HTTP request dispatch start and headers receipt plus pool reuse hint.
    pub fn record_dispatch(&self, start: Instant, headers: Instant, reused: bool) {
        self.dispatch_start_ns
            .store(offset_ns(self.t0, start), Ordering::Relaxed);
        self.headers_recv_ns
            .store(offset_ns(self.t0, headers), Ordering::Relaxed);
        self.connection_reused.store(reused, Ordering::Relaxed);
    }

    /// Records wire arrival vs post-SSE emission timestamps for one TCP byte chunk.
    pub fn record_chunk_step(&self, recv_at: Instant, done_at: Instant, emitted_delta: bool) {
        if let Ok(mut guard) = self.inner.lock() {
            if emitted_delta {
                if guard.first_token_receipt_ns.is_none() {
                    guard.first_token_receipt_ns = Some(offset_ns(self.t0, recv_at));
                }
                if let Some(prev) = guard.prev_chunk_recv {
                    let itl = u32::try_from(recv_at.saturating_duration_since(prev).as_micros())
                        .unwrap_or(u32::MAX);
                    if guard.server_itl_us.len() < 4096 {
                        guard.server_itl_us.push(itl);
                    }
                }
                guard.prev_chunk_recv = Some(recv_at);
            }
            let ovh = u32::try_from(done_at.saturating_duration_since(recv_at).as_micros())
                .unwrap_or(u32::MAX);
            if guard.engine_overhead_us.len() < 4096 {
                guard.engine_overhead_us.push(ovh);
            }
        }
    }

    /// Records terminal stream exit timestamp and status.
    pub fn record_completion(&self, end_at: Instant, ok: bool, cancelled: bool) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.completion_ns = Some(offset_ns(self.t0, end_at));
            guard.completed_ok = ok;
            guard.cancelled = cancelled;
        }
    }

    /// Extracts an owned snapshot of all collected stream timing metrics.
    #[must_use]
    pub fn snapshot(&self) -> StreamTimingSnapshot {
        let mut snap = StreamTimingSnapshot {
            serialize_start_ns: self.serialize_start_ns.load(Ordering::Relaxed),
            serialize_end_ns: self.serialize_end_ns.load(Ordering::Relaxed),
            dispatch_start_ns: self.dispatch_start_ns.load(Ordering::Relaxed),
            headers_recv_ns: self.headers_recv_ns.load(Ordering::Relaxed),
            connection_reused: self.connection_reused.load(Ordering::Relaxed),
            ..StreamTimingSnapshot::default()
        };
        if let Ok(guard) = self.inner.lock() {
            snap.first_token_receipt_ns = guard.first_token_receipt_ns;
            snap.completion_ns = guard.completion_ns;
            snap.completed_ok = guard.completed_ok;
            snap.cancelled = guard.cancelled;
            snap.server_itl_us = guard.server_itl_us.clone();
            snap.engine_overhead_us = guard.engine_overhead_us.clone();
        }
        snap
    }

    /// Converts captured stream milestones into canonical [`StageTiming`] records.
    #[must_use]
    pub fn to_stage_timings(&self, ok: bool, cancelled: bool) -> Vec<StageTiming> {
        let snap = self.snapshot();
        let mut out = Vec::with_capacity(5);
        out.push(StageTiming {
            stage: LifecycleStage::PromptSerialization,
            start_ns: snap.serialize_start_ns,
            end_ns: snap.serialize_end_ns,
            elapsed_ns: snap
                .serialize_end_ns
                .saturating_sub(snap.serialize_start_ns),
            exclusive_ns: snap
                .serialize_end_ns
                .saturating_sub(snap.serialize_start_ns),
            ok: true,
            cancelled: false,
            queue_wait_ns: 0,
            op_id: Some("wire_json".to_owned()),
        });
        out.push(StageTiming {
            stage: LifecycleStage::ConnectionReuse,
            start_ns: snap.dispatch_start_ns,
            end_ns: snap.headers_recv_ns,
            elapsed_ns: if snap.connection_reused {
                0
            } else {
                snap.headers_recv_ns.saturating_sub(snap.dispatch_start_ns)
            },
            exclusive_ns: 0,
            ok: snap.headers_recv_ns > 0,
            cancelled,
            queue_wait_ns: 0,
            op_id: Some(
                if snap.connection_reused {
                    "pool_reused"
                } else {
                    "pool_connect_or_first"
                }
                .to_owned(),
            ),
        });
        let disp_elapsed = snap.headers_recv_ns.saturating_sub(snap.dispatch_start_ns);
        out.push(StageTiming {
            stage: LifecycleStage::InferenceDispatch,
            start_ns: snap.dispatch_start_ns,
            end_ns: snap.headers_recv_ns,
            elapsed_ns: disp_elapsed,
            exclusive_ns: disp_elapsed,
            ok: snap.headers_recv_ns > 0,
            cancelled,
            queue_wait_ns: 0,
            op_id: Some("http_send".to_owned()),
        });
        if let Some(ft_ns) = snap.first_token_receipt_ns {
            let ftr_elapsed = ft_ns.saturating_sub(snap.headers_recv_ns);
            out.push(StageTiming {
                stage: LifecycleStage::FirstTokenReceipt,
                start_ns: snap.headers_recv_ns,
                end_ns: ft_ns,
                elapsed_ns: ftr_elapsed,
                exclusive_ns: ftr_elapsed,
                ok,
                cancelled,
                queue_wait_ns: 0,
                op_id: Some("sse_first_chunk".to_owned()),
            });
        }
        if let Some(comp_ns) = snap.completion_ns {
            let comp_start = snap.first_token_receipt_ns.unwrap_or(snap.headers_recv_ns);
            let comp_elapsed = comp_ns.saturating_sub(comp_start);
            out.push(StageTiming {
                stage: LifecycleStage::ResponseCompletion,
                start_ns: comp_start,
                end_ns: comp_ns,
                elapsed_ns: comp_elapsed,
                exclusive_ns: comp_elapsed,
                ok: snap.completed_ok && ok,
                cancelled: snap.cancelled || cancelled,
                queue_wait_ns: 0,
                op_id: Some("sse_stream".to_owned()),
            });
        }
        out
    }
}
