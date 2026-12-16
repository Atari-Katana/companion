//! Public read/toggle accessors and inspector helpers for `ChatWorkspaceView`.
//!
//! 1. Responsibility: Exposes view state getters and panel toggles used by sub-views and GPUI tests.
//! 2. Why it exists: Keeps `crates/ui/src/chat/state.rs` well below the 500-line ceiling.
//! 3. Architectural boundaries: Submodule of `chat::view`; pure in-memory accessors.
//! 4. Dependencies: `companion-{core,emotion}`, `crate::{beacons,calendar,chat,layout,theme,typography}`.
//! 5. Relationships: Methods defined here live on `super::view::ChatWorkspaceView`.

use companion_core::{
    Beacon, BeaconState, CalendarEvent, ConversationId, ConversationRecord, LibraryFileRecord,
    LibraryFileStatus, MessageId, MessageRecord, PersonaRecord, QuietHoursConfig, RoutineRecord,
    TaskRecord, ToolExecutionRecord, VerificationReport, VerifyStage,
};
use companion_emotion::EmotionInspectorState;

use crate::beacons::BeaconFilterTab;
use crate::calendar::CalendarTab;
use crate::chat::composer::ChatComposer;
use crate::chat::view::ChatWorkspaceView;
use crate::layout::InspectorPane;
use crate::theme::ThemeMode;
use crate::typography::FontManager;

impl ChatWorkspaceView {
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
