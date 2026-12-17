//! Per-conversation serialized turn execution coordinator and background task owner.
//!
//! 1. Responsibility: Serializes turns within each conversation, permits parallel conversations, and drains cleanly.
//! 2. Why it exists: Prevents unawaited cancel races, zombie queued turns, and orphan background tasks on delete/shutdown.
//! 3. Architectural boundaries: Async Tokio coordinator; lock hierarchy is strictly `lanes -> lane.state` (never across `.await`).
//! 4. Dependencies: `tokio`, `tokio-util`, `tracing`, `companion-core`.
//! 5. Relationships: Owned by `AppRuntime` and `CommandContext`; invokes `turn_runner::execute_turn_in_lane`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use companion_core::tuning::current_tuning;
use companion_core::{ConversationId, PersonaId, TurnId};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::commands::CommandContext;
use crate::turn_runner::execute_turn_in_lane;

const DRAIN_TIMEOUT: Duration = Duration::from_secs(3);

/// A submitted user turn waiting on a conversation lane worker.
pub(crate) struct QueuedTurn {
    pub turn_id: TurnId,
    pub conversation_id: ConversationId,
    pub persona_id: PersonaId,
    pub text: String,
    pub enqueue_at: Instant,
    pub cancel: CancellationToken,
    pub superseded: bool,
}

struct ActiveTurnSlot {
    turn_id: TurnId,
    cancel: CancellationToken,
}

struct BgTaskSlot {
    cancel: CancellationToken,
    handle: JoinHandle<()>,
}

struct LaneState {
    closed: bool,
    persona_id: PersonaId,
    pending: VecDeque<QueuedTurn>,
    active_turn: Option<ActiveTurnSlot>,
    bg_tasks: Vec<BgTaskSlot>,
}

struct ConversationLane {
    state: Mutex<LaneState>,
    notify: Notify,
    worker_handle: Mutex<Option<JoinHandle<()>>>,
}

/// Coordinates per-conversation turn serialization and lifecycle draining across conversations.
pub(crate) struct ConversationCoordinator {
    lanes: Mutex<HashMap<ConversationId, Arc<ConversationLane>>>,
    shutdown: CancellationToken,
}

impl ConversationCoordinator {
    pub(crate) fn new(shutdown: CancellationToken) -> Self {
        Self {
            lanes: Mutex::new(HashMap::new()),
            shutdown,
        }
    }

    /// Submits a new turn for `conversation_id`, cancelling any active turn and superseding queued ones
    /// without blocking the command loop for other conversations.
    pub(crate) fn submit_turn(
        &self,
        conversation_id: ConversationId,
        persona_id: PersonaId,
        text: String,
        ctx: CommandContext,
    ) {
        if self.shutdown.is_cancelled() {
            return;
        }
        let preempt_bg = current_tuning().pipeline.preempt_background_on_send;

        let mut new_worker_lane: Option<Arc<ConversationLane>> = None;
        let target_lane = {
            let mut lanes = self.lanes.lock().expect("coordinator lanes lock");
            if preempt_bg {
                for lane in lanes.values() {
                    if let Ok(mut st) = lane.state.lock() {
                        st.bg_tasks.retain(|b| !b.handle.is_finished());
                        for bg in &st.bg_tasks {
                            bg.cancel.cancel();
                        }
                    }
                }
            }

            let needs_fresh = lanes
                .get(&conversation_id)
                .is_none_or(|l| !l.state.lock().is_ok_and(|st| !st.closed));
            if needs_fresh {
                let lane = Arc::new(ConversationLane {
                    state: Mutex::new(LaneState {
                        closed: false,
                        persona_id,
                        pending: VecDeque::new(),
                        active_turn: None,
                        bg_tasks: Vec::new(),
                    }),
                    notify: Notify::new(),
                    worker_handle: Mutex::new(None),
                });
                lanes.insert(conversation_id, Arc::clone(&lane));
                new_worker_lane = Some(Arc::clone(&lane));
                lane
            } else {
                Arc::clone(lanes.get(&conversation_id).expect("lane present"))
            }
        };

        if let Some(lane_for_worker) = new_worker_lane {
            let lane_c = Arc::clone(&lane_for_worker);
            let ctx_c = ctx.clone();
            let handle = tokio::spawn(async move {
                run_lane_worker(lane_c, ctx_c).await;
            });
            if let Ok(mut wh) = lane_for_worker.worker_handle.lock() {
                *wh = Some(handle);
            }
        }

        let turn = QueuedTurn {
            turn_id: TurnId::new(),
            conversation_id,
            persona_id,
            text,
            enqueue_at: Instant::now(),
            cancel: self.shutdown.child_token(),
            superseded: false,
        };

        if let Ok(mut st) = target_lane.state.lock() {
            if st.closed {
                return;
            }
            st.persona_id = persona_id;
            if let Some(ref active) = st.active_turn {
                active.cancel.cancel();
            }
            for queued in &mut st.pending {
                queued.superseded = true;
            }
            st.pending.push_back(turn);
        }
        target_lane.notify.notify_one();
    }

    /// Cancels the active turn AND any unstarted queued turns on `conversation_id`.
    pub(crate) fn cancel_conversation(&self, conversation_id: ConversationId) {
        let lane = {
            let lanes = self.lanes.lock().expect("coordinator lanes lock");
            lanes.get(&conversation_id).cloned()
        };
        let Some(lane) = lane else {
            return;
        };
        if let Ok(mut st) = lane.state.lock() {
            if let Some(ref active) = st.active_turn {
                active.cancel.cancel();
            }
            for queued in st.pending.drain(..) {
                queued.cancel.cancel();
            }
        }
    }

    /// Registers a per-conversation background post-turn task so delete/persona-switch/shutdown drain it.
    pub(crate) fn register_bg_task(
        &self,
        conversation_id: ConversationId,
        cancel: CancellationToken,
        handle: JoinHandle<()>,
    ) {
        let lane = {
            let lanes = self.lanes.lock().expect("coordinator lanes lock");
            lanes.get(&conversation_id).cloned()
        };
        let Some(lane) = lane else {
            cancel.cancel();
            handle.abort();
            return;
        };
        if let Ok(mut st) = lane.state.lock() {
            st.bg_tasks.retain(|b| !b.handle.is_finished());
            if st.closed || self.shutdown.is_cancelled() {
                cancel.cancel();
                handle.abort();
            } else {
                st.bg_tasks.push(BgTaskSlot { cancel, handle });
            }
        } else {
            cancel.cancel();
            handle.abort();
        }
    }

    /// Cancels and awaits completion of all active/queued turns and background tasks for `conversation_id`.
    pub(crate) async fn cancel_and_drain_conversation(&self, conversation_id: ConversationId) {
        let lane = {
            let mut lanes = self.lanes.lock().expect("coordinator lanes lock");
            lanes.remove(&conversation_id)
        };
        if let Some(lane) = lane {
            drain_lanes(vec![lane]).await;
        }
    }

    /// Cancels and awaits all lanes belonging to `persona_id`.
    pub(crate) async fn cancel_and_drain_persona(&self, persona_id: PersonaId) {
        let removed: Vec<Arc<ConversationLane>> = {
            let mut lanes = self.lanes.lock().expect("coordinator lanes lock");
            let cids: Vec<ConversationId> = lanes
                .iter()
                .filter_map(|(cid, lane)| {
                    lane.state
                        .lock()
                        .ok()
                        .filter(|st| st.persona_id == persona_id)
                        .map(|_| *cid)
                })
                .collect();
            cids.into_iter()
                .filter_map(|cid| lanes.remove(&cid))
                .collect()
        };
        if !removed.is_empty() {
            drain_lanes(removed).await;
        }
    }

    /// Cancels and awaits all active/queued turns and background tasks across every conversation.
    pub(crate) async fn cancel_and_drain_all(&self) {
        let all: Vec<Arc<ConversationLane>> = {
            let mut lanes = self.lanes.lock().expect("coordinator lanes lock");
            lanes.drain().map(|(_, lane)| lane).collect()
        };
        if !all.is_empty() {
            drain_lanes(all).await;
        }
    }
}

async fn drain_lanes(lanes: Vec<Arc<ConversationLane>>) {
    let mut handles: Vec<JoinHandle<()>> = Vec::new();
    for lane in &lanes {
        if let Ok(mut st) = lane.state.lock() {
            st.closed = true;
            for q in st.pending.drain(..) {
                q.cancel.cancel();
            }
            if let Some(ref active) = st.active_turn {
                active.cancel.cancel();
            }
            for bg in st.bg_tasks.drain(..) {
                bg.cancel.cancel();
                handles.push(bg.handle);
            }
        }
        lane.notify.notify_waiters();
        if let Ok(mut wh) = lane.worker_handle.lock()
            && let Some(h) = wh.take()
        {
            handles.push(h);
        }
    }

    let deadline = tokio::time::Instant::now() + DRAIN_TIMEOUT;
    for mut handle in handles {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            handle.abort();
            continue;
        }
        if tokio::time::timeout(remaining, &mut handle).await.is_err() {
            tracing::warn!("Conversation lane drain exceeded 3s timeout; aborting task");
            handle.abort();
        }
    }
}

async fn run_lane_worker(lane: Arc<ConversationLane>, ctx: CommandContext) {
    loop {
        let notified = lane.notify.notified();
        tokio::pin!(notified);

        let next_turn = {
            let Ok(mut st) = lane.state.lock() else {
                break;
            };
            if st.closed || ctx.shutdown.is_cancelled() {
                break;
            }
            if let Some(q) = st.pending.pop_front() {
                if !q.superseded && !q.cancel.is_cancelled() {
                    st.active_turn = Some(ActiveTurnSlot {
                        turn_id: q.turn_id,
                        cancel: q.cancel.clone(),
                    });
                }
                Some(q)
            } else {
                None
            }
        };

        if let Some(queued) = next_turn {
            let turn_id = queued.turn_id;
            execute_turn_in_lane(queued, &ctx).await;
            if let Ok(mut st) = lane.state.lock()
                && st
                    .active_turn
                    .as_ref()
                    .is_some_and(|active| active.turn_id == turn_id)
            {
                st.active_turn = None;
            }
            continue;
        }

        tokio::select! {
            biased;
            _ = ctx.shutdown.cancelled() => break,
            _ = notified => {}
        }
    }
}
