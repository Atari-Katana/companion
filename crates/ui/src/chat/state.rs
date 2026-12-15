//! Inbound `UiEvent` state mutation and read accessors for `ChatWorkspaceView`.
//!
//! 1. Responsibility: Handles incoming `UiEvent` messages and provides state accessors/helpers.
//! 2. Why it exists: Keeps `crates/ui/src/chat/view.rs` concise and well under the 500-line ceiling.
//! 3. Architectural boundaries: Submodule of `chat::view`; mutates `ChatWorkspaceView` fields cleanly.
//! 4. Dependencies: `companion-{core,emotion}`, `crate::bridge::UiEvent`, `crate::chat::composer`.
//! 5. Relationships: Methods defined here live on `super::view::ChatWorkspaceView`.

use std::collections::HashMap;

use companion_core::{
    Beacon, BeaconSeverity, BeaconState, CalendarEvent, ConversationId, ConversationRecord,
    EngineHealthState, LibraryFileRecord, LibraryFileStatus, MessageId, MessageRecord,
    MessageStatus, PersonaRecord, QuietHoursConfig, RoutineRecord, TaskRecord, ToolExecutionRecord,
    VerificationReport, VerifyStage,
};
use companion_emotion::EmotionInspectorState;

use crate::beacons::BeaconFilterTab;
use crate::bridge::UiEvent;
use crate::calendar::CalendarTab;
use crate::chat::composer::ChatComposer;
use crate::chat::view::ChatWorkspaceView;
use crate::layout::InspectorPane;
use crate::theme::ThemeMode;
use crate::typography::FontManager;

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
                if same_conv {
                    let streaming: HashMap<MessageId, MessageRecord> = self
                        .messages
                        .iter()
                        .filter(|m| m.status == MessageStatus::Streaming)
                        .map(|m| (m.id, m.clone()))
                        .collect();
                    self.messages = messages
                        .into_iter()
                        .map(|m| streaming.get(&m.id).cloned().unwrap_or(m))
                        .collect();
                } else {
                    self.messages = messages;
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
            }
            UiEvent::ConversationsUpdated {
                conversations,
                active_conversation,
            } => {
                self.conversations = conversations;
                self.active_conversation = Some(active_conversation);
            }
            UiEvent::TypographyUpdated { .. } => {}
            UiEvent::MessageAdded(msg) => {
                if self.active_conversation == Some(msg.conversation_id) {
                    self.messages.push(msg);
                    self.scroll_handle.scroll_to_bottom();
                }
            }
            UiEvent::StreamContentDelta { message_id, delta } => {
                if let Some(m) = self.messages.iter_mut().find(|m| m.id == message_id) {
                    m.content.push_str(&delta);
                    self.scroll_handle.scroll_to_bottom();
                }
            }
            UiEvent::StreamReasoningDelta { message_id, delta } => {
                if let Some(m) = self.messages.iter_mut().find(|m| m.id == message_id) {
                    m.reasoning_content
                        .get_or_insert_with(String::new)
                        .push_str(&delta);
                    self.scroll_handle.scroll_to_bottom();
                }
            }
            UiEvent::StreamFinished {
                message_id,
                token_count,
            } => {
                if let Some(m) = self.messages.iter_mut().find(|m| m.id == message_id) {
                    m.status = MessageStatus::Completed;
                    m.token_count = token_count;
                }
            }
            UiEvent::StreamCancelled { message_id } => {
                if let Some(m) = self.messages.iter_mut().find(|m| m.id == message_id) {
                    m.status = MessageStatus::Cancelled;
                }
            }
            UiEvent::StreamError { message_id, error } => {
                if let Some(id) = message_id
                    && let Some(m) = self.messages.iter_mut().find(|m| m.id == id)
                {
                    m.status = MessageStatus::Error;
                    if m.content.is_empty() {
                        m.content = error.clone();
                    }
                }
                self.action_banner_error = Some(error);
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
            UiEvent::VerificationProgress { message_id, stage } => {
                self.verify_stages.insert(message_id, stage);
            }
            UiEvent::VerificationReportReady { message_id, report } => {
                self.verify_stages.remove(&message_id);
                self.verify_reports.insert(message_id, *report);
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
                if self.messages.iter().any(|m| m.id == rec.message_id) {
                    let list = self.tool_executions.entry(rec.message_id).or_default();
                    if let Some(existing) = list.iter_mut().find(|item| item.id == rec.id) {
                        *existing = rec;
                    } else {
                        list.push(rec);
                    }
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

    /// Toggles expansion of a message's reasoning trace.
    pub fn toggle_reasoning(&mut self, message_id: MessageId) {
        if !self.expanded_reasoning.remove(&message_id) {
            self.expanded_reasoning.insert(message_id);
        }
    }

    /// Toggles expansion of a message's Chain of Verification provenance breakdown.
    pub fn toggle_verification_panel(&mut self, message_id: MessageId) {
        if !self.expanded_verifications.remove(&message_id) {
            self.expanded_verifications.insert(message_id);
        }
    }

    /// Returns a read-only slice of rendered messages (useful for GPUI assertions).
    #[must_use]
    pub fn messages(&self) -> &[MessageRecord] {
        &self.messages
    }

    /// Returns true if a reasoning block is expanded.
    #[must_use]
    pub fn is_reasoning_expanded(&self, id: MessageId) -> bool {
        self.expanded_reasoning.contains(&id)
    }
    /// Returns persisted/live Rig tool execution cards for `message_id`.
    #[must_use]
    pub fn tool_executions_for(&self, id: MessageId) -> &[ToolExecutionRecord] {
        self.tool_executions.get(&id).map_or(&[], Vec::as_slice)
    }
    /// Returns whether Rig agent tools are toggled ON.
    #[must_use]
    pub const fn tools_enabled(&self) -> bool {
        self.tools_enabled
    }
    /// Returns the currently active persona record, if hydrated.
    #[must_use]
    pub const fn active_persona(&self) -> Option<&PersonaRecord> {
        self.active_persona.as_ref()
    }
    /// Returns the currently displayed emotion inspector state, if hydrated.
    #[must_use]
    pub const fn emotion_state(&self) -> Option<&EmotionInspectorState> {
        self.emotion.as_ref()
    }
    /// Returns the displayed Engram fact count for the active persona.
    #[must_use]
    pub const fn fact_count(&self) -> usize {
        self.fact_count
    }
    /// Returns all tracked `~/library` file records.
    #[must_use]
    pub fn library_files(&self) -> &[LibraryFileRecord] {
        &self.library_files
    }
    /// Returns newly stabilized library files awaiting user decision.
    #[must_use]
    pub fn new_library_files(&self) -> Vec<&LibraryFileRecord> {
        self.library_files
            .iter()
            .filter(|f| f.status == LibraryFileStatus::New)
            .collect()
    }
    /// Returns true when Chain of Verification is toggled ON for turns.
    #[must_use]
    pub const fn verify_enabled(&self) -> bool {
        self.verify_enabled
    }
    /// Returns the persisted verification provenance report for `message_id`, if present.
    #[must_use]
    pub fn verification_report(&self, id: MessageId) -> Option<&VerificationReport> {
        self.verify_reports.get(&id)
    }
    /// Returns active CoV stage for `message_id`, if verification is still in progress.
    #[must_use]
    pub fn verification_stage(&self, id: MessageId) -> Option<&VerifyStage> {
        self.verify_stages.get(&id)
    }
    /// Returns true if a message's verification breakdown is expanded.
    #[must_use]
    pub fn is_verification_expanded(&self, id: MessageId) -> bool {
        self.expanded_verifications.contains(&id)
    }
    /// Selects the active Calendar sub-view tab.
    pub fn set_calendar_tab(&mut self, tab: CalendarTab) {
        self.calendar_tab = tab;
    }
    /// Returns the currently selected Calendar tab.
    #[must_use]
    pub const fn calendar_tab(&self) -> CalendarTab {
        self.calendar_tab
    }
    /// Returns hydrated calendar events.
    #[must_use]
    pub fn calendar_events(&self) -> &[CalendarEvent] {
        &self.calendar_events
    }
    /// Returns hydrated tasks.
    #[must_use]
    pub fn calendar_tasks(&self) -> &[TaskRecord] {
        &self.calendar_tasks
    }
    /// Returns hydrated recurring routines.
    #[must_use]
    pub fn calendar_routines(&self) -> &[RoutineRecord] {
        &self.calendar_routines
    }
    /// Returns the active composer handle for direct interaction in tests.
    #[must_use]
    pub fn composer_mut(&mut self) -> &mut ChatComposer {
        &mut self.composer
    }
    /// Returns all currently scoped Attention Beacons sorted by salience.
    #[must_use]
    pub fn beacons(&self) -> &[Beacon] {
        &self.beacons
    }
    /// Returns active scoped Attention Beacons.
    #[must_use]
    pub fn active_beacons(&self) -> Vec<&Beacon> {
        self.beacons
            .iter()
            .filter(|b| b.state == BeaconState::Active)
            .collect()
    }
    /// Returns the current Beacon Drawer filter tab.
    #[must_use]
    pub const fn beacon_tab(&self) -> BeaconFilterTab {
        self.beacon_tab
    }
    /// Selects a Beacon Drawer filter tab.
    pub fn set_beacon_tab(&mut self, tab: BeaconFilterTab) {
        self.beacon_tab = tab;
    }
    /// Returns true if the Attention Beacons Inspector pane is currently open.
    #[must_use]
    pub fn show_beacons(&self) -> bool {
        self.active_inspector == Some(InspectorPane::Beacons)
    }
    /// Toggles the Attention Beacon Drawer visibility.
    pub fn toggle_beacon_drawer(&mut self) {
        self.toggle_inspector(InspectorPane::Beacons);
    }
    /// Returns the currently active single-slot right-hand [`InspectorPane`], if any.
    #[must_use]
    pub const fn active_inspector(&self) -> Option<InspectorPane> {
        self.active_inspector
    }
    /// Explicitly opens or closes the single-slot Inspector Studio.
    pub fn set_inspector(&mut self, pane: Option<InspectorPane>) {
        self.active_inspector = pane;
        if pane == Some(InspectorPane::Beacons) {
            self.beacon_pulse = false;
            if self.toast_beacon.take().is_some() {
                self.toast_generation = self.toast_generation.wrapping_add(1);
            }
        }
        if pane != Some(InspectorPane::Personas) {
            self.pending_delete_persona = None;
        }
        if pane != Some(InspectorPane::Threads) {
            self.renaming_conversation = None;
        }
    }
    /// Toggles a specific [`InspectorPane`] in the single-slot right-hand studio.
    pub fn toggle_inspector(&mut self, pane: InspectorPane) {
        let next = if self.active_inspector == Some(pane) {
            None
        } else {
            Some(pane)
        };
        self.set_inspector(next);
    }
    /// Returns the currently selected workbench [`ThemeMode`].
    #[must_use]
    pub const fn theme_mode(&self) -> ThemeMode {
        self.theme_mode
    }
    /// Returns the active transient toast beacon, if any.
    #[must_use]
    pub const fn toast_beacon(&self) -> Option<&Beacon> {
        self.toast_beacon.as_ref()
    }
    /// Returns the monotonic generation counter for the current transient toast beacon.
    #[must_use]
    pub const fn toast_generation(&self) -> u64 {
        self.toast_generation
    }
    /// Dismisses the active toast beacon only if `generation` matches the current generation.
    pub fn dismiss_toast_if_generation(&mut self, generation: u64) -> bool {
        if self.toast_generation == generation && self.toast_beacon.is_some() {
            self.toast_beacon = None;
            self.toast_generation = self.toast_generation.wrapping_add(1);
            true
        } else {
            false
        }
    }
    /// Manually dismisses the active toast beacon and advances its generation counter.
    pub fn dismiss_toast(&mut self) {
        if self.toast_beacon.take().is_some() {
            self.toast_generation = self.toast_generation.wrapping_add(1);
        }
    }
    /// Returns the active Quiet Hours / Focus Mode configuration.
    #[must_use]
    pub const fn quiet_config(&self) -> &QuietHoursConfig {
        &self.quiet_config
    }
    /// Returns the engine health error banner text, if any.
    #[must_use]
    pub fn engine_banner_error(&self) -> Option<&str> {
        self.engine_banner_error.as_deref()
    }
    /// Returns the action/stream error banner text, if any.
    #[must_use]
    pub fn action_banner_error(&self) -> Option<&str> {
        self.action_banner_error.as_deref()
    }
    /// Returns the current engine model ID, if known.
    #[must_use]
    pub fn engine_model(&self) -> Option<&str> {
        self.engine_model.as_deref()
    }
    /// Returns whether the Beacon pulse highlight is active.
    #[must_use]
    pub const fn beacon_pulse(&self) -> bool {
        self.beacon_pulse
    }
    /// Returns hydrated conversations for the active persona.
    #[must_use]
    pub fn conversations(&self) -> &[ConversationRecord] {
        &self.conversations
    }
    /// Returns the active conversation ID, if hydrated.
    #[must_use]
    pub const fn active_conversation_id(&self) -> Option<ConversationId> {
        self.active_conversation
    }
    /// Returns the workspace font manager.
    #[must_use]
    pub const fn fonts(&self) -> &FontManager {
        &self.fonts
    }
}
