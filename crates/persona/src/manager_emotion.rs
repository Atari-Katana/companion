//! Persona-scoped emotion affect, epoch-guarded LLM appraisals, heartbeat tick, and snapshot flush.
//!
//! 1. Responsibility: Isolates affect state updates and guards delayed LLM appraisals via `(PersonaId, affect_epoch)`.
//! 2. Why it exists: Keeps `manager.rs` well under 500 lines and prevents stale post-turn appraisals corrupting newer turns/personas.
//! 3. Architectural boundaries: Submodule of `PersonaManager`; acquires short `active` lock and `switch_lock` cleanly.
//! 4. Dependencies: `companion-{core,emotion}`, `crate::{PersonaError, PersonaManager}`.
//! 5. Relationships: Called by `crates/app/{turn_runner,emotion_appraisal,subscribers}.rs`.

use companion_core::{DomainEvent, EventBus, PersonaId};
use companion_emotion::{
    EmotionDeltaReport, EmotionDirection, EmotionInspectorState, EmotionState,
};

use crate::error::PersonaError;
use crate::manager::{ActiveSession, PersonaManager};

impl PersonaManager {
    /// Returns the currently active persona ID paired with its monotonic `affect_epoch`.
    ///
    /// Note: `affect_epoch` advances on persona switches and conversational affect updates,
    /// NEVER on periodic 1Hz [`Self::tick_active_emotion`] decay ticks.
    #[must_use]
    pub fn active_affect_epoch(&self) -> (PersonaId, u64) {
        let act = self.active.read().expect("active persona lock");
        (act.persona.id, act.affect_epoch)
    }

    /// Applies deterministic affect from a user message only if `expected_persona_id` is currently active.
    /// Returns the new `(affect_epoch, report, inspector_view)`, or `None` if the active persona changed.
    #[must_use]
    pub fn apply_user_affect_for_persona(
        &self,
        expected_persona_id: PersonaId,
        text: &str,
    ) -> Option<(u64, EmotionDeltaReport, EmotionInspectorState)> {
        let (epoch, report, view) = {
            let mut act = self.active.write().expect("active persona lock");
            if act.persona.id != expected_persona_id {
                return None;
            }
            apply_user_affect_on_session(&mut act, text)
        };
        publish_emotion_delta(&self.event_bus, expected_persona_id, &report);
        Some((epoch, report, view))
    }

    /// Applies an external LLM-appraised affect delta only if `(expected_persona_id, expected_epoch)`
    /// still matches the active session, preventing stale background tasks from overwriting newer state.
    #[must_use]
    pub fn apply_external_appraisal_for_persona(
        &self,
        expected_persona_id: PersonaId,
        expected_epoch: u64,
        delta: EmotionState,
        direction: EmotionDirection,
        has_memory_cue: bool,
    ) -> Option<(EmotionDeltaReport, EmotionInspectorState)> {
        let (report, view) = {
            let mut act = self.active.write().expect("active persona lock");
            if act.persona.id != expected_persona_id || act.affect_epoch != expected_epoch {
                return None;
            }
            apply_external_appraisal_on_session(&mut act, delta, direction, has_memory_cue)
        };
        publish_emotion_delta(&self.event_bus, expected_persona_id, &report);
        Some((report, view))
    }

    /// Applies deterministic affect from a user message to whichever persona is currently active.
    #[must_use]
    pub fn apply_user_affect(&self, text: &str) -> (EmotionDeltaReport, EmotionInspectorState) {
        let (pid, (_epoch, report, view)) = {
            let mut act = self.active.write().expect("active persona lock");
            (act.persona.id, apply_user_affect_on_session(&mut act, text))
        };
        publish_emotion_delta(&self.event_bus, pid, &report);
        (report, view)
    }

    /// Applies an external LLM-appraised affect delta to whichever persona is currently active.
    #[must_use]
    pub fn apply_external_appraisal(
        &self,
        delta: EmotionState,
        direction: EmotionDirection,
        has_memory_cue: bool,
    ) -> (EmotionDeltaReport, EmotionInspectorState) {
        let (pid, (report, view)) = {
            let mut act = self.active.write().expect("active persona lock");
            let pid = act.persona.id;
            let res =
                apply_external_appraisal_on_session(&mut act, delta, direction, has_memory_cue);
            (pid, res)
        };
        publish_emotion_delta(&self.event_bus, pid, &report);
        (report, view)
    }

    /// Advances the active persona's emotion engine by one heartbeat tick (does NOT invalidate `affect_epoch`).
    #[must_use]
    pub fn tick_active_emotion(&self) -> EmotionInspectorState {
        let mut act = self.active.write().expect("active persona lock");
        act.emotion.tick()
    }

    /// Flushes active persona's emotion snapshot to SQLite only if dirty.
    pub async fn flush_active_emotion_if_dirty(&self) -> Result<bool, PersonaError> {
        let _guard = self.switch_lock.lock().await;
        let maybe_snap = {
            let act = self.active.read().expect("active persona lock");
            if !act.emotion.is_dirty() {
                None
            } else {
                Some((
                    act.persona.id,
                    act.emotion.snapshot_json()?,
                    act.emotion.dirty_seq(),
                ))
            }
        };
        let Some((pid, json, seq)) = maybe_snap else {
            return Ok(false);
        };
        let wrote = self.persona_repo.save_emotion_snapshot(pid, &json).await?;
        let mut act = self.active.write().expect("active persona lock");
        if act.persona.id == pid {
            act.emotion.mark_clean_if_seq(seq);
        }
        Ok(wrote)
    }
}

fn apply_user_affect_on_session(
    act: &mut ActiveSession,
    text: &str,
) -> (u64, EmotionDeltaReport, EmotionInspectorState) {
    act.affect_epoch = act.affect_epoch.wrapping_add(1);
    let report = act.emotion.apply_user_message(text);
    let view = act.emotion.inspector_view();
    (act.affect_epoch, report, view)
}

fn apply_external_appraisal_on_session(
    act: &mut ActiveSession,
    delta: EmotionState,
    direction: EmotionDirection,
    has_memory_cue: bool,
) -> (EmotionDeltaReport, EmotionInspectorState) {
    act.affect_epoch = act.affect_epoch.wrapping_add(1);
    let report = act
        .emotion
        .apply_external_appraisal(delta, direction, has_memory_cue);
    let view = act.emotion.inspector_view();
    (report, view)
}

fn publish_emotion_delta(event_bus: &EventBus, persona_id: PersonaId, report: &EmotionDeltaReport) {
    if report.delta_magnitude >= 0.05 {
        event_bus.publish(DomainEvent::EmotionUpdated {
            persona_id,
            dominant_emotion: report.dominant_emotion.clone(),
            delta_magnitude: report.delta_magnitude,
        });
    }
}
