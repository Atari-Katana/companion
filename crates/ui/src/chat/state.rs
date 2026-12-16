//! Inbound `UiEvent` state mutation and read accessors for `ChatWorkspaceView`.
//!
//! 1. Responsibility: Handles incoming `UiEvent` messages and provides state accessors/helpers.
//! 2. Why it exists: Keeps `crates/ui/src/chat/view.rs` concise and well under the 500-line ceiling.
//! 3. Architectural boundaries: Submodule of `chat::view`; mutates `ChatWorkspaceView` fields cleanly.
//! 4. Dependencies: `companion-{core,emotion}`, `crate::bridge::UiEvent`, `crate::chat::composer`.
//! 5. Relationships: Methods defined here live on `super::view::ChatWorkspaceView`.

use crate::bridge::UiEvent;
use crate::chat::stream_state::{StreamErrorFinish, TerminalMessageSnapshot, upsert_tool_record};
use crate::chat::view::ChatWorkspaceView;
use crate::layout::InspectorPane;
use companion_core::{BeaconSeverity, BeaconState, EngineHealthState};

impl ChatWorkspaceView {
    /// Applies an inbound [`UiEvent`] cleanly to view state (also directly callable in GPUI tests).
    pub fn apply_ui_event(&mut self, event: UiEvent) {
        match event {
            UiEvent::Hydrated {
                persona_name,
                conversations,
                active_conversation,
                messages,
            } => {
                let same_conv = self.active_conversation == Some(active_conversation);
                self.persona_name = persona_name;
                self.conversations = conversations;
                self.active_conversation = Some(active_conversation);
                if !same_conv {
                    self.tool_executions.clear();
                    self.verify_stages.clear();
                    self.verify_reports.clear();
                    self.expanded_reasoning.clear();
                    self.expanded_verifications.clear();
                    self.action_banner_error = None;
                    self.copied_code_id = None;
                    self.renaming_conversation = None;
                    self.scroll_handle.scroll_to_bottom();
                }
                self.stream_state.reconcile_hydrated(
                    active_conversation,
                    messages,
                    &mut self.messages,
                    &mut self.verify_stages,
                    &mut self.tool_executions,
                );
            }
            UiEvent::ConversationsUpdated {
                persona_id,
                conversations,
                active_conversation: _,
            } => {
                let same_persona = self
                    .active_persona
                    .as_ref()
                    .is_none_or(|p| p.id == persona_id);
                if same_persona {
                    self.stream_state.prune_conversations(&conversations);
                    self.conversations = conversations;
                }
            }
            UiEvent::TypographyUpdated { .. } => {}
            UiEvent::MessageAdded(msg) => {
                if self.stream_state.on_message_added(
                    msg,
                    self.active_conversation,
                    &mut self.messages,
                ) {
                    self.scroll_handle.scroll_to_bottom();
                }
            }
            UiEvent::TurnStarted {
                conversation_id,
                message_id,
                turn_id,
            } => {
                self.stream_state.record_turn_started(
                    conversation_id,
                    message_id,
                    turn_id,
                    self.active_persona.as_ref().map(|p| p.id),
                    &self.messages,
                );
            }
            UiEvent::StreamContentDelta {
                conversation_id,
                message_id,
                turn_id,
                delta,
            } => {
                if self.stream_state.on_content_delta(
                    conversation_id,
                    message_id,
                    turn_id,
                    &delta,
                    self.active_conversation,
                    &mut self.messages,
                ) {
                    self.scroll_handle.scroll_to_bottom();
                }
            }
            UiEvent::StreamReasoningDelta {
                conversation_id,
                message_id,
                turn_id,
                delta,
            } => {
                if self.stream_state.on_reasoning_delta(
                    conversation_id,
                    message_id,
                    turn_id,
                    &delta,
                    self.active_conversation,
                    &mut self.messages,
                ) {
                    self.scroll_handle.scroll_to_bottom();
                }
            }
            UiEvent::StreamFinished {
                conversation_id,
                message_id,
                turn_id,
                final_content,
                final_reasoning,
                token_count,
            } => {
                self.stream_state.finish_terminal(
                    Some(conversation_id),
                    Some(message_id),
                    Some(turn_id),
                    TerminalMessageSnapshot {
                        status: companion_core::MessageStatus::Completed,
                        content: final_content,
                        reasoning_content: final_reasoning,
                        token_count,
                    },
                    &mut self.messages,
                    &mut self.verify_stages,
                );
            }
            UiEvent::StreamCancelled {
                conversation_id,
                message_id,
                turn_id,
                final_content,
                final_reasoning,
            } => {
                self.stream_state.finish_terminal(
                    Some(conversation_id),
                    Some(message_id),
                    Some(turn_id),
                    TerminalMessageSnapshot {
                        status: companion_core::MessageStatus::Cancelled,
                        content: final_content,
                        reasoning_content: final_reasoning,
                        token_count: None,
                    },
                    &mut self.messages,
                    &mut self.verify_stages,
                );
            }
            UiEvent::StreamError {
                conversation_id,
                message_id,
                turn_id,
                final_content,
                final_reasoning,
                error,
            } => {
                self.stream_state.finish_error_terminal(
                    StreamErrorFinish {
                        cid: conversation_id,
                        message_id,
                        turn_id,
                        final_content,
                        final_reasoning,
                        error: &error,
                    },
                    &mut self.messages,
                    &mut self.verify_stages,
                );
                if conversation_id.is_none() || conversation_id == self.active_conversation {
                    self.action_banner_error = Some(error);
                }
            }
            UiEvent::EngineStatus {
                state,
                model_id,
                latency_ms,
                error_summary,
            } => {
                self.engine_state = state;
                if model_id.is_some() || self.engine_state != EngineHealthState::Healthy {
                    self.engine_model = model_id;
                }
                self.engine_latency_ms = latency_ms;
                if let Some(err) = error_summary
                    && self.engine_state != EngineHealthState::Healthy
                {
                    self.engine_banner_error = Some(format!("Dreadnought: {err}"));
                } else if self.engine_state == EngineHealthState::Healthy {
                    self.engine_banner_error = None;
                }
            }
            UiEvent::PersonasUpdated {
                personas,
                active_persona,
                emotion,
                fact_count,
            } => {
                let changed = self.active_persona.as_ref().map(|p| p.id) != Some(active_persona.id);
                self.persona_name = active_persona.name.clone();
                self.personas = personas;
                self.active_persona = Some(*active_persona);
                self.emotion = Some(emotion);
                self.fact_count = fact_count;
                if changed {
                    self.stream_state.clear();
                    self.composer.set_text("");
                    self.beacon_pulse = false;
                    self.pending_delete_persona = None;
                    self.renaming_conversation = None;
                } else if let Some(pid) = self.pending_delete_persona
                    && !self.personas.iter().any(|p| p.id == pid)
                {
                    self.pending_delete_persona = None;
                }
            }
            UiEvent::EmotionStateUpdated(emotion) => {
                if self
                    .active_persona
                    .as_ref()
                    .is_some_and(|p| p.id == emotion.persona_id)
                {
                    self.emotion = Some(emotion);
                }
            }
            UiEvent::MemoryFactsUpdated {
                persona_id,
                fact_count,
            } => {
                if self.active_persona.as_ref().map(|p| p.id) == Some(persona_id) {
                    self.fact_count = fact_count;
                }
            }
            UiEvent::LibraryFilesUpdated(files) => self.library_files = files,
            UiEvent::VerificationSettingChanged(enabled) => self.verify_enabled = enabled,
            UiEvent::VerificationProgress {
                conversation_id,
                message_id,
                turn_id,
                stage,
            } => {
                if !self.stream_state.on_verify_progress(
                    conversation_id,
                    message_id,
                    turn_id,
                    stage.clone(),
                ) {
                    return;
                }
                if self.active_conversation.is_none()
                    || self.active_conversation == Some(conversation_id)
                {
                    self.verify_stages.insert(message_id, stage);
                }
            }
            UiEvent::VerificationReportReady {
                conversation_id,
                message_id,
                turn_id,
                report,
            } => {
                if !self
                    .stream_state
                    .on_verify_report_ready(conversation_id, message_id, turn_id)
                {
                    return;
                }
                if self.active_conversation.is_none()
                    || self.active_conversation == Some(conversation_id)
                {
                    self.verify_stages.remove(&message_id);
                    self.verify_reports.insert(message_id, *report);
                }
            }
            UiEvent::CalendarUpdated {
                events,
                tasks,
                routines,
            } => {
                self.calendar_events = events;
                self.calendar_tasks = tasks;
                self.calendar_routines = routines;
            }
            UiEvent::ToolsSettingChanged(enabled) => self.tools_enabled = enabled,
            UiEvent::ToolExecutionUpdated(rec) => {
                self.stream_state.on_tool_updated(&rec);
                if self.messages.iter().any(|m| m.id == rec.message_id) {
                    let list = self.tool_executions.entry(rec.message_id).or_default();
                    upsert_tool_record(list, rec);
                }
            }
            UiEvent::BeaconsUpdated {
                beacons,
                rules,
                quiet_config,
                toast_beacon,
            } => {
                let open = self.active_inspector == Some(InspectorPane::Beacons);
                let has_new = beacons.iter().any(|b| {
                    b.state == BeaconState::Active
                        && b.severity >= BeaconSeverity::Actionable
                        && !self.beacons.iter().any(|old| old.id == b.id)
                });
                if !open && has_new && !quiet_config.reduced_motion {
                    self.beacon_pulse = true;
                }
                self.beacons = beacons;
                self.beacon_rules = rules;
                self.quiet_config = quiet_config;
                if open {
                    if self.toast_beacon.take().is_some() {
                        self.toast_generation = self.toast_generation.wrapping_add(1);
                    }
                } else if let Some(toast) = toast_beacon {
                    self.toast_beacon = Some(*toast);
                    self.toast_generation = self.toast_generation.wrapping_add(1);
                } else if let Some(ref cur) = self.toast_beacon
                    && !self
                        .beacons
                        .iter()
                        .any(|b| b.id == cur.id && b.state == BeaconState::Active)
                {
                    self.toast_beacon = None;
                    self.toast_generation = self.toast_generation.wrapping_add(1);
                }
            }
        }
    }
}
