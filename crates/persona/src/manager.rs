//! Atomic persona switching, emotion snapshot coordination, and CRUD manager.
//!
//! 1. Responsibility: Maintains the active `PersonaRecord` + `PersonaEmotionSession` and switches atomically.
//! 2. Why it exists: Ensures conversation history, emotion state, and Engram scope swap without bleed.
//! 3. Architectural boundaries: Service coordinator using an async switch mutex + sync state lock.
//! 4. Dependencies: `tokio`, `tracing`, `companion-{core,emotion,memory,storage}`.
//! 5. Relationships: Wired into `crates/app` runtime and `heartbeat` emotion tick/flush subscribers.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use companion_core::{
    ConversationId, ConversationRecord, DomainEvent, EventBus, MessageRecord, PersonaId,
    PersonaRecord, VoiceMetadata,
};
use companion_emotion::{
    EmotionDeltaReport, EmotionDirection, EmotionInspectorState, EmotionState,
    PersonaEmotionSession,
};
use companion_memory::EngramMemoryService;
use companion_storage::{ChatRepository, Database, PersonaRepository};
use tokio::sync::Mutex;

use crate::error::PersonaError;

/// Parameters for creating a new persona profile.
#[derive(Debug, Clone)]
pub struct PersonaCreateParams {
    /// Display name.
    pub name: String,
    /// System prompt.
    pub system_prompt: String,
    /// Optional local portrait image path.
    pub portrait_path: Option<PathBuf>,
    /// Voice metadata configuration.
    pub voice_config: VoiceMetadata,
    /// Baseline PAD `[pleasure, arousal, dominance]`.
    pub baseline_pad: [f32; 3],
    /// Decay rate `0.0..=1.0`.
    pub decay_rate: f32,
}

/// Immutable snapshot of the currently active persona session for prompt assembly and UI hydration.
#[derive(Debug, Clone)]
pub struct ActivePersonaSnapshot {
    /// Active persona record.
    pub persona: PersonaRecord,
    /// Active conversation ID.
    pub active_conversation: ConversationId,
    /// Conversations owned by this persona.
    pub conversations: Vec<ConversationRecord>,
    /// Chronological messages of `active_conversation`.
    pub messages: Vec<MessageRecord>,
    /// Natural-language affective prompt prose.
    pub emotion_prose: String,
    /// Detailed emotion inspector state.
    pub emotion_inspector: EmotionInspectorState,
}

pub(crate) struct ActiveSession {
    pub(crate) persona: PersonaRecord,
    emotion: PersonaEmotionSession,
    pub(crate) active_conversation: ConversationId,
    pub(crate) conversations: Vec<ConversationRecord>,
    pub(crate) messages: Vec<MessageRecord>,
}

/// Thread-safe manager owning persona CRUD and atomic switching.
#[derive(Clone)]
pub struct PersonaManager {
    persona_repo: PersonaRepository,
    pub(crate) chat_repo: ChatRepository,
    memory: EngramMemoryService,
    event_bus: EventBus,
    pub(crate) switch_lock: Arc<Mutex<()>>,
    pub(crate) active: Arc<RwLock<ActiveSession>>,
}

impl PersonaManager {
    /// Initializes `PersonaManager`, restoring the last active persona, its emotion snapshot, and conversations.
    pub async fn initialize(
        db: &Database,
        memory: EngramMemoryService,
        event_bus: EventBus,
    ) -> Result<Self, PersonaError> {
        let chat_repo = ChatRepository::new(db.clone());
        let persona_repo = PersonaRepository::new(db.clone());
        let active_id = chat_repo.ensure_default_persona().await?;
        let session = load_session(&persona_repo, &chat_repo, active_id).await?;

        Ok(Self {
            persona_repo,
            chat_repo,
            memory,
            event_bus,
            switch_lock: Arc::new(Mutex::new(())),
            active: Arc::new(RwLock::new(session)),
        })
    }

    /// Returns a consistent snapshot of the currently active persona session.
    #[must_use]
    pub fn active_snapshot(&self) -> ActivePersonaSnapshot {
        let guard = self.active.read().expect("active persona lock poisoned");
        snapshot_from_session(&guard)
    }

    /// Lists all personas in storage.
    pub async fn list_personas(&self) -> Result<Vec<PersonaRecord>, PersonaError> {
        Ok(self.persona_repo.list_personas().await?)
    }

    /// Creates a new persona and an initial `"General"` conversation for it.
    pub async fn create_persona(
        &self,
        params: PersonaCreateParams,
    ) -> Result<PersonaRecord, PersonaError> {
        let rec = self
            .persona_repo
            .create_persona(
                params.name,
                params.system_prompt,
                params.portrait_path,
                params.voice_config,
                params.baseline_pad,
                params.decay_rate,
            )
            .await?;
        let _ = self
            .chat_repo
            .create_conversation(rec.id, "General")
            .await?;
        Ok(rec)
    }

    /// Updates persona fields and refreshes the active in-memory record and emotion baseline if selected.
    pub async fn update_persona(&self, mut persona: PersonaRecord) -> Result<(), PersonaError> {
        persona.baseline_pad = persona.baseline_pad.map(|v| {
            if v.is_finite() {
                v.clamp(-1.0, 1.0)
            } else {
                0.0
            }
        });
        persona.decay_rate = if persona.decay_rate.is_finite() {
            persona.decay_rate.clamp(0.0, 1.0)
        } else {
            0.05
        };
        let _guard = self.switch_lock.lock().await;
        self.persona_repo.update_persona(&persona).await?;
        if let Ok(mut guard) = self.active.write()
            && guard.persona.id == persona.id
        {
            guard
                .emotion
                .update_baseline_and_decay(persona.baseline_pad, persona.decay_rate);
            guard.persona = persona;
        }
        Ok(())
    }

    /// Atomically switches to `target_id`, persisting outgoing emotion state with zero bleed.
    pub async fn switch_persona(
        &self,
        target_id: PersonaId,
    ) -> Result<ActivePersonaSnapshot, PersonaError> {
        let _guard = self.switch_lock.lock().await;
        self.switch_persona_locked(target_id).await
    }

    async fn switch_persona_locked(
        &self,
        target_id: PersonaId,
    ) -> Result<ActivePersonaSnapshot, PersonaError> {
        let outgoing = {
            let act = self.active.read().expect("active persona lock");
            if act.persona.id == target_id {
                return Ok(snapshot_from_session(&act));
            }
            (
                act.persona.id,
                act.active_conversation,
                act.emotion.snapshot_json()?,
            )
        };

        // Persist outgoing state before loading target
        let _ = self
            .persona_repo
            .save_emotion_snapshot(outgoing.0, &outgoing.2)
            .await?;
        let _ = self
            .chat_repo
            .set_app_state(&conv_cursor_key(outgoing.0), &format!("\"{}\"", outgoing.1))
            .await?;

        let new_session = load_session(&self.persona_repo, &self.chat_repo, target_id).await?;
        let _ = self
            .chat_repo
            .set_app_state("active_persona_id", &format!("\"{target_id}\""))
            .await?;
        let _ = self
            .chat_repo
            .set_app_state(
                "active_conversation_id",
                &format!("\"{}\"", new_session.active_conversation),
            )
            .await?;

        let snap = {
            let mut act = self.active.write().expect("active persona lock");
            *act = new_session;
            snapshot_from_session(&act)
        };

        self.event_bus.publish(DomainEvent::PersonaSwitched {
            from: outgoing.0,
            to: target_id,
        });

        Ok(snap)
    }

    /// Safeguarded delete: prevents deleting the last persona, switches away if active, and purges Engram scope.
    pub async fn delete_persona(
        &self,
        id: PersonaId,
    ) -> Result<ActivePersonaSnapshot, PersonaError> {
        let _guard = self.switch_lock.lock().await;
        let personas = self.persona_repo.list_personas().await?;
        if personas.len() <= 1 {
            return Err(PersonaError::Storage(
                companion_storage::StorageError::InvalidOperation(
                    "cannot delete the sole remaining persona".to_owned(),
                ),
            ));
        }

        let current_id = self.active.read().expect("active persona lock").persona.id;
        if current_id == id
            && let Some(fallback) = personas.iter().find(|p| p.id != id)
        {
            self.switch_persona_locked(fallback.id).await?;
        }

        self.persona_repo.delete_persona(id).await?;
        let _ = self.memory.delete_persona_memory(id).await?;

        let (active_pid, active_cid) = {
            let act = self.active.read().expect("active persona lock");
            (act.persona.id, act.active_conversation)
        };
        let mut convs = self.chat_repo.list_conversations(active_pid).await?;
        if convs.is_empty() {
            convs.push(
                self.chat_repo
                    .create_conversation(active_pid, "General")
                    .await?,
            );
        }
        let resolved_cid = if convs.iter().any(|c| c.id == active_cid) {
            active_cid
        } else {
            convs[0].id
        };
        let msgs = self.chat_repo.list_messages(resolved_cid).await?;

        let mut act = self.active.write().expect("active persona lock");
        act.conversations = convs;
        act.active_conversation = resolved_cid;
        act.messages = msgs;
        Ok(snapshot_from_session(&act))
    }

    /// Updates active conversation pointer in the active session (must belong to active persona).
    pub async fn select_conversation(
        &self,
        conversation_id: ConversationId,
    ) -> Result<ActivePersonaSnapshot, PersonaError> {
        let _guard = self.switch_lock.lock().await;
        let pid = self.active.read().expect("active persona lock").persona.id;
        let convs = self.chat_repo.list_conversations(pid).await?;
        if !convs.iter().any(|c| c.id == conversation_id) {
            return Err(PersonaError::Storage(
                companion_storage::StorageError::InvalidOperation(format!(
                    "conversation {conversation_id} does not belong to persona {pid}"
                )),
            ));
        }
        let msgs = self.chat_repo.list_messages(conversation_id).await?;
        let _ = self
            .chat_repo
            .set_app_state("active_conversation_id", &format!("\"{conversation_id}\""))
            .await?;
        let _ = self
            .chat_repo
            .set_app_state(&conv_cursor_key(pid), &format!("\"{conversation_id}\""))
            .await?;

        let mut act = self.active.write().expect("active persona lock");
        act.conversations = convs;
        act.active_conversation = conversation_id;
        act.messages = msgs;
        Ok(snapshot_from_session(&act))
    }

    /// Applies deterministic affect from a user message to the active persona's emotion engine.
    #[must_use]
    pub fn apply_user_affect(&self, text: &str) -> (EmotionDeltaReport, EmotionInspectorState) {
        let (pid, report, view) = {
            let mut act = self.active.write().expect("active persona lock");
            let report = act.emotion.apply_user_message(text);
            let view = act.emotion.inspector_view();
            (act.persona.id, report, view)
        };
        if report.delta_magnitude >= 0.05 {
            self.event_bus.publish(DomainEvent::EmotionUpdated {
                persona_id: pid,
                dominant_emotion: report.dominant_emotion.clone(),
                delta_magnitude: report.delta_magnitude,
            });
        }
        (report, view)
    }

    /// Applies an external LLM-appraised affect delta to the active persona's emotion engine.
    #[must_use]
    pub fn apply_external_appraisal(
        &self,
        delta: EmotionState,
        direction: EmotionDirection,
        has_memory_cue: bool,
    ) -> (EmotionDeltaReport, EmotionInspectorState) {
        let (pid, report, view) = {
            let mut act = self.active.write().expect("active persona lock");
            let report = act
                .emotion
                .apply_external_appraisal(delta, direction, has_memory_cue);
            let view = act.emotion.inspector_view();
            (act.persona.id, report, view)
        };
        if report.delta_magnitude >= 0.05 {
            self.event_bus.publish(DomainEvent::EmotionUpdated {
                persona_id: pid,
                dominant_emotion: report.dominant_emotion.clone(),
                delta_magnitude: report.delta_magnitude,
            });
        }
        (report, view)
    }

    /// Advances the active persona's emotion engine by one heartbeat tick.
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

pub(crate) fn snapshot_from_session(session: &ActiveSession) -> ActivePersonaSnapshot {
    let emotion_inspector = session.emotion.inspector_view();
    ActivePersonaSnapshot {
        persona: session.persona.clone(),
        active_conversation: session.active_conversation,
        conversations: session.conversations.clone(),
        messages: session.messages.clone(),
        emotion_prose: emotion_inspector.prompt_prose.clone(),
        emotion_inspector,
    }
}

pub(crate) fn conv_cursor_key(pid: PersonaId) -> String {
    format!("persona_cursor_{pid}")
}

async fn load_session(
    persona_repo: &PersonaRepository,
    chat_repo: &ChatRepository,
    persona_id: PersonaId,
) -> Result<ActiveSession, PersonaError> {
    let persona = persona_repo
        .get_persona(persona_id)
        .await?
        .ok_or(PersonaError::NotFound(persona_id))?;

    let mut emotion =
        PersonaEmotionSession::new(persona.id, persona.baseline_pad, persona.decay_rate);
    if let Some(snap_json) = persona_repo.load_emotion_snapshot(persona.id).await?
        && let Err(err) = emotion.restore_from_json(&snap_json)
    {
        tracing::warn!(
            %err,
            persona_id = %persona.id,
            "Corrupt emotion snapshot JSON; resetting to baseline"
        );
    }

    let mut conversations = chat_repo.list_conversations(persona.id).await?;
    if conversations.is_empty() {
        let created = chat_repo.create_conversation(persona.id, "General").await?;
        conversations.push(created);
    }

    let active_conversation = chat_repo
        .get_app_state(&conv_cursor_key(persona.id))
        .await
        .ok()
        .flatten()
        .and_then(|s| s.trim_matches('"').parse::<ConversationId>().ok())
        .filter(|cid| conversations.iter().any(|c| c.id == *cid))
        .unwrap_or(conversations[0].id);

    let messages = chat_repo.list_messages(active_conversation).await?;

    Ok(ActiveSession {
        persona,
        emotion,
        active_conversation,
        conversations,
        messages,
    })
}
