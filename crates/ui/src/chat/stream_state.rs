//! Authoritative per-conversation streaming buffer and commutative terminal reconciliation.
//!
//! 1. Responsibility: Tracks background streams across conversation switches and reconciles stale hydration.
//! 2. Why it exists: Prevents cross-conversation contamination, lost deltas, and stuck `Streaming` cards.
//! 3. Architectural boundaries: Submodule of `chat`; pure in-memory UI state.
//! 4. Dependencies: `companion-core`.
//! 5. Relationships: Owned by `ChatWorkspaceView` and driven from `crates/ui/src/chat/state.rs`.

use std::collections::{HashMap, VecDeque};

use companion_core::{
    ConversationId, MessageId, MessageRecord, MessageRole, MessageStatus, PersonaId,
    ToolExecutionRecord, TurnId, VerifyStage,
};

const MAX_TERMINAL_CACHE: usize = 256;

#[derive(Debug, Clone)]
pub(crate) struct InFlightStreamState {
    pub(crate) turn_id: Option<TurnId>,
    pub(crate) message: MessageRecord,
    pub(crate) verify_stage: Option<VerifyStage>,
    pub(crate) tools: Vec<ToolExecutionRecord>,
}

#[derive(Debug, Clone)]
pub(crate) struct TerminalMessageSnapshot {
    pub(crate) status: MessageStatus,
    pub(crate) content: String,
    pub(crate) reasoning_content: Option<String>,
    pub(crate) token_count: Option<u32>,
}

#[derive(Debug)]
pub(crate) struct StreamErrorFinish<'a> {
    pub(crate) cid: Option<ConversationId>,
    pub(crate) message_id: Option<MessageId>,
    pub(crate) turn_id: Option<TurnId>,
    pub(crate) final_content: Option<String>,
    pub(crate) final_reasoning: Option<String>,
    pub(crate) error: &'a str,
}

#[derive(Debug, Default)]
pub(crate) struct ChatStreamState {
    in_flight: HashMap<ConversationId, InFlightStreamState>,
    recently_terminal: HashMap<MessageId, TerminalMessageSnapshot>,
    terminal_order: VecDeque<MessageId>,
}

impl ChatStreamState {
    pub(crate) fn clear(&mut self) {
        self.in_flight.clear();
        self.recently_terminal.clear();
        self.terminal_order.clear();
    }

    pub(crate) fn prune_conversations(
        &mut self,
        conversations: &[companion_core::ConversationRecord],
    ) {
        self.in_flight
            .retain(|cid, _| conversations.iter().any(|c| c.id == *cid));
    }

    pub(crate) fn finish_error_terminal(
        &mut self,
        err_info: StreamErrorFinish<'_>,
        view_messages: &mut [MessageRecord],
        verify_stages: &mut HashMap<MessageId, VerifyStage>,
    ) {
        let StreamErrorFinish {
            cid,
            message_id,
            turn_id,
            final_content,
            final_reasoning,
            error,
        } = err_info;
        let existing_live = cid
            .and_then(|c| self.in_flight.get(&c))
            .filter(|live| Some(live.message.id) == message_id)
            .map(|live| (&live.message.content, &live.message.reasoning_content));
        let existing_view = message_id
            .and_then(|mid| view_messages.iter().find(|m| m.id == mid))
            .map(|m| (&m.content, &m.reasoning_content));

        let content = match final_content {
            Some(fc) => fc,
            None => existing_live
                .map(|(c, _)| c)
                .filter(|c| !c.is_empty())
                .or_else(|| existing_view.map(|(c, _)| c).filter(|c| !c.is_empty()))
                .cloned()
                .unwrap_or_else(|| error.to_owned()),
        };
        let reasoning_content = final_reasoning.or_else(|| {
            existing_live
                .and_then(|(_, r)| r.clone())
                .or_else(|| existing_view.and_then(|(_, r)| r.clone()))
        });
        self.finish_terminal(
            cid,
            message_id,
            turn_id,
            TerminalMessageSnapshot {
                status: MessageStatus::Error,
                content,
                reasoning_content,
                token_count: None,
            },
            view_messages,
            verify_stages,
        );
    }

    pub(crate) fn record_turn_started(
        &mut self,
        cid: ConversationId,
        message_id: MessageId,
        turn_id: TurnId,
        active_persona_id: Option<PersonaId>,
        view_messages: &[MessageRecord],
    ) {
        if self.recently_terminal.contains_key(&message_id) {
            return;
        }
        if let Some(existing) = self.in_flight.get_mut(&cid)
            && existing.message.id == message_id
        {
            existing.turn_id = Some(turn_id);
            return;
        }
        let template = view_messages
            .iter()
            .find(|m| m.id == message_id && m.conversation_id == cid)
            .cloned()
            .unwrap_or_else(|| MessageRecord {
                id: message_id,
                conversation_id: cid,
                persona_id: active_persona_id.unwrap_or_default(),
                role: MessageRole::Assistant,
                content: String::new(),
                reasoning_content: None,
                status: MessageStatus::Streaming,
                token_count: None,
                created_at: chrono::Utc::now(),
            });
        self.in_flight.insert(
            cid,
            InFlightStreamState {
                turn_id: Some(turn_id),
                message: template,
                verify_stage: None,
                tools: Vec::new(),
            },
        );
    }

    pub(crate) fn on_message_added(
        &mut self,
        msg: MessageRecord,
        active_conversation: Option<ConversationId>,
        view_messages: &mut Vec<MessageRecord>,
    ) -> bool {
        let cid = msg.conversation_id;
        let mut effective = msg.clone();
        if let Some(term) = self.recently_terminal.get(&msg.id) {
            apply_terminal_snapshot(&mut effective, term);
        } else if msg.status == MessageStatus::Streaming {
            if let Some(existing) = self.in_flight.get_mut(&cid)
                && existing.message.id == msg.id
            {
                // Preserve any buffered deltas if MessageAdded arrives after TurnStarted/deltas.
                if existing.message.content.is_empty() && !msg.content.is_empty() {
                    existing.message.content = msg.content.clone();
                }
                existing.message.persona_id = msg.persona_id;
                existing.message.created_at = msg.created_at;
                effective = existing.message.clone();
            } else {
                self.in_flight.insert(
                    cid,
                    InFlightStreamState {
                        turn_id: None,
                        message: msg,
                        verify_stage: None,
                        tools: Vec::new(),
                    },
                );
            }
        }

        if active_conversation == Some(cid) {
            upsert_view_message(view_messages, effective);
            return true;
        }
        false
    }

    pub(crate) fn on_content_delta(
        &mut self,
        cid: ConversationId,
        message_id: MessageId,
        turn_id: TurnId,
        delta: &str,
        active_conversation: Option<ConversationId>,
        view_messages: &mut [MessageRecord],
    ) -> bool {
        if self.recently_terminal.contains_key(&message_id) {
            return false;
        }
        if !self.matches_or_binds_live_mut(cid, message_id, turn_id, |live| {
            if live.message.status == MessageStatus::Streaming {
                live.message.content.push_str(delta);
            }
        }) {
            return false;
        }
        if active_conversation == Some(cid)
            && let Some(m) = view_messages
                .iter_mut()
                .find(|m| m.id == message_id && m.status == MessageStatus::Streaming)
        {
            m.content.push_str(delta);
            return true;
        }
        false
    }

    pub(crate) fn on_reasoning_delta(
        &mut self,
        cid: ConversationId,
        message_id: MessageId,
        turn_id: TurnId,
        delta: &str,
        active_conversation: Option<ConversationId>,
        view_messages: &mut [MessageRecord],
    ) -> bool {
        if self.recently_terminal.contains_key(&message_id) {
            return false;
        }
        if !self.matches_or_binds_live_mut(cid, message_id, turn_id, |live| {
            if live.message.status == MessageStatus::Streaming {
                live.message
                    .reasoning_content
                    .get_or_insert_with(String::new)
                    .push_str(delta);
            }
        }) {
            return false;
        }
        if active_conversation == Some(cid)
            && let Some(m) = view_messages
                .iter_mut()
                .find(|m| m.id == message_id && m.status == MessageStatus::Streaming)
        {
            m.reasoning_content
                .get_or_insert_with(String::new)
                .push_str(delta);
            return true;
        }
        false
    }

    pub(crate) fn on_verify_progress(
        &mut self,
        cid: ConversationId,
        message_id: MessageId,
        turn_id: TurnId,
        stage: VerifyStage,
    ) -> bool {
        if self.recently_terminal.contains_key(&message_id) {
            return false;
        }
        self.matches_or_binds_live_mut(cid, message_id, turn_id, |live| {
            live.verify_stage = Some(stage);
        })
    }

    pub(crate) fn on_verify_report_ready(
        &mut self,
        cid: ConversationId,
        message_id: MessageId,
        turn_id: Option<TurnId>,
    ) -> bool {
        if let Some(live) = self.in_flight.get_mut(&cid)
            && live.message.id == message_id
        {
            if let (Some(tid), Some(live_tid)) = (turn_id, live.turn_id)
                && live_tid != tid
            {
                return false;
            }
            live.verify_stage = None;
        }
        true
    }

    pub(crate) fn on_tool_updated(&mut self, rec: &ToolExecutionRecord) {
        for live in self.in_flight.values_mut() {
            if live.message.id == rec.message_id {
                upsert_tool_record(&mut live.tools, rec.clone());
                break;
            }
        }
    }

    pub(crate) fn finish_terminal(
        &mut self,
        cid: Option<ConversationId>,
        message_id: Option<MessageId>,
        turn_id: Option<TurnId>,
        snapshot: TerminalMessageSnapshot,
        view_messages: &mut [MessageRecord],
        verify_stages: &mut HashMap<MessageId, VerifyStage>,
    ) {
        if let Some(mid) = message_id {
            if self.recently_terminal.contains_key(&mid) {
                return;
            }
            verify_stages.remove(&mid);
            self.record_terminal_snapshot(mid, snapshot.clone());
            if let Some(m) = view_messages.iter_mut().find(|m| m.id == mid) {
                apply_terminal_snapshot(m, &snapshot);
            }
        }
        if let (Some(conv_id), Some(mid)) = (cid, message_id)
            && let Some(live) = self.in_flight.get(&conv_id)
        {
            let turn_matches = match (turn_id, live.turn_id) {
                (Some(tid), Some(live_tid)) => live_tid == tid,
                _ => true,
            };
            if live.message.id == mid && turn_matches {
                self.in_flight.remove(&conv_id);
            }
        }
    }

    pub(crate) fn reconcile_hydrated(
        &mut self,
        active_conv: ConversationId,
        incoming: Vec<MessageRecord>,
        view_messages: &mut Vec<MessageRecord>,
        verify_stages: &mut HashMap<MessageId, VerifyStage>,
        tool_executions: &mut HashMap<MessageId, Vec<ToolExecutionRecord>>,
    ) {
        let mut reconciled = Vec::with_capacity(incoming.len() + 1);
        let mut seen_ids = std::collections::HashSet::with_capacity(incoming.len() + 1);
        for mut m in incoming {
            if !seen_ids.insert(m.id) {
                continue;
            }
            if m.status == MessageStatus::Streaming {
                if let Some(term) = self.recently_terminal.get(&m.id) {
                    apply_terminal_snapshot(&mut m, term);
                } else if let Some(live) = self.in_flight.get(&active_conv)
                    && live.message.id == m.id
                {
                    m = live.message.clone();
                }
            }
            reconciled.push(m);
        }

        if let Some(live) = self.in_flight.get(&active_conv) {
            if let Some(ref st) = live.verify_stage {
                verify_stages.insert(live.message.id, st.clone());
            }
            if !live.tools.is_empty() {
                let entry = tool_executions.entry(live.message.id).or_default();
                for rec in &live.tools {
                    upsert_tool_record(entry, rec.clone());
                }
            }
            if !seen_ids.contains(&live.message.id)
                && !self.recently_terminal.contains_key(&live.message.id)
            {
                reconciled.push(live.message.clone());
            }
        }
        *view_messages = reconciled;
    }

    fn matches_or_binds_live_mut(
        &mut self,
        cid: ConversationId,
        message_id: MessageId,
        turn_id: TurnId,
        mutate: impl FnOnce(&mut InFlightStreamState),
    ) -> bool {
        let Some(live) = self.in_flight.get_mut(&cid) else {
            return true;
        };
        if live.message.id != message_id {
            return false;
        }
        match live.turn_id {
            None => live.turn_id = Some(turn_id),
            Some(live_tid) if live_tid != turn_id => return false,
            Some(_) => {}
        }
        mutate(live);
        true
    }

    fn record_terminal_snapshot(&mut self, mid: MessageId, snap: TerminalMessageSnapshot) {
        if !self.recently_terminal.contains_key(&mid) {
            while self.terminal_order.len() >= MAX_TERMINAL_CACHE {
                if let Some(oldest) = self.terminal_order.pop_front() {
                    self.recently_terminal.remove(&oldest);
                }
            }
            self.terminal_order.push_back(mid);
        }
        self.recently_terminal.insert(mid, snap);
    }
}

pub(crate) fn apply_terminal_snapshot(msg: &mut MessageRecord, snap: &TerminalMessageSnapshot) {
    msg.status = snap.status;
    msg.content = snap.content.clone();
    msg.reasoning_content = snap.reasoning_content.clone();
    msg.token_count = snap.token_count;
}

pub(crate) fn upsert_tool_record(list: &mut Vec<ToolExecutionRecord>, rec: ToolExecutionRecord) {
    if let Some(existing) = list.iter_mut().find(|item| item.id == rec.id) {
        *existing = rec;
    } else {
        list.push(rec);
    }
}

fn upsert_view_message(view_messages: &mut Vec<MessageRecord>, msg: MessageRecord) {
    if let Some(existing) = view_messages.iter_mut().find(|m| m.id == msg.id) {
        if existing.status == MessageStatus::Streaming {
            if existing.content.is_empty() && !msg.content.is_empty() {
                existing.content = msg.content;
            }
            if existing.reasoning_content.is_none() && msg.reasoning_content.is_some() {
                existing.reasoning_content = msg.reasoning_content;
            }
            if msg.status != MessageStatus::Streaming {
                existing.status = msg.status;
                existing.token_count = msg.token_count;
            }
        }
    } else {
        view_messages.push(msg);
    }
}
